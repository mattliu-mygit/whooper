// The messages between Whooper's page and the program that shows it, Prompting Time, page protocol
// 2, which prompting-time-plugin.json names as page.protocol. Prompting Time hosts the page in an
// iframe sandboxed to scripts only (sandbox="allow-scripts"), so the page reaches nothing else: no
// network, no Tauri, no local server. Every message is a JSON object with `version` 2, `type`, and
// only the fields its type lists. Prompting Time drops a message that does not fit, and so does the
// page.
//
// Page -> host:
//   ready                      The page listens. The host then sends the route the user opened, if any.
//   call {id, action, args}    Runs one of the manifest's actions with args after the action's own
//                              command. The host answers with result or error, with the call's id as
//                              reply_to. Prompting Time runs only an action the manifest declares, and
//                              one marked confirm only after the user confirms it: it runs the command
//                              with --print, shows what it printed, and runs it again with --expect
//                              <fingerprint>, so the page never passes either flag.
//   open_url {id, url}         Opens url in the user's browser, since the sandbox lets the page open
//                              no link itself. Prompting Time opens only an https URL whose origin
//                              prompting-time-plugin.json lists in page.open_urls (https://github.com)
//                              and answers with result (json null) or error, with the id as reply_to.
//   open_file {id, path}       Opens the file at the absolute path in the Mac's default app for it, such
//                              as Preview, for Open in Preview on an image of a PR's description.
//                              Prompting Time opens only an image or PDF inside a folder of Whooper's
//                              state folder that prompting-time-plugin.json lists in page.open_files
//                              (runs), and answers as for open_url. A Prompting Time from before
//                              open_file drops it unanswered, so the page stops waiting after
//                              OPEN_FILE_WAIT_MS.
//   start {id}                 Asks Prompting Time to start bin/whooper-run, Whooper's start command, as
//                              its Start does, for Check now's Start while whooper-run isn't running.
//                              Prompting Time starts only the page's own plugin's start command, does
//                              nothing while it runs, and answers with result (json null) once it
//                              runs, or error with why it did not start, such as a missing program.
//                              A Prompting Time from before start drops it unanswered, so the page
//                              stops waiting after START_WAIT_MS.
// Host -> page:
//   result {reply_to, json}    What the action printed: JSON when it printed JSON, else the text.
//   error {reply_to?, message, stage?, exit_code?, stderr?}
//                              The action failed or was refused, with its message to show, such as
//                              whooper-draft's refusal, or the user cancelled the confirmation. stage
//                              says how far the call got: cancelled (the user cancelled the
//                              confirmation), preview (submit's --print refused, which the
//                              confirmation showed), or run; absent when Prompting Time refused the
//                              call itself. When Whooper's command refused, exit_code (null on a
//                              signal) and stderr say how, such as whooper-submit's exit 11 or 12.
//   open {route}               The user opened an item or blocker of whooper-status's status format 2,
//                              from a row or Command-J: /reviews/<run-id> or /causes/<cause-id>, or
//                              Whooper's name, which opens the home route /.
//   changed {files}            Files changed in Whooper's state folder, relative to it, such as
//                              runs/<run-id>/drafts.json, or null when more changed than one event
//                              lists. The page reads again with call.
//   theme {mode}               Whether Prompting Time shows light or dark ("light" or "dark"), once
//                              the page is ready and whenever it switches. The page shows the same
//                              with solid-ditto's applyTheme; before the first one, it
//                              follows the system's setting.
//
// The actions the page calls, each with the arguments it adds:
//   status                     bin/whooper-status --json: Whooper's row, the causes, and the reviews
//                              of the last 30 days, for the open review's header
//   reviews [--since <time>]   bin/whooper reviews: every review since the start of the span the
//                              lists show, and each older one that still waits on you, for the tabs
//   show-review <run-id>       bin/whooper-show --json <run-id>: the review the page shows
//   show-review <run-id> --asks
//                              bin/whooper-show --asks: only the review's asks, for an answer
//                              that streams in
//   show-review <run-id> --activity
//                              bin/whooper show --activity: only the review's steps and the end of
//                              its setup.log, for a running review's step list and the Steps
//                              view of any review
//   show-review <run-id> --file <path> --side head --lines <first>-<last>
//                              bin/whooper show --file: lines of a changed file at the review's head
//                              commit, read from the repo's clone, for Show more lines; a FileLines
//   draft <run-id> [<op> [<finding>] [<text>]], draft <run-id> add <path> <side> <line> <text>
//   [--from-ask <ask-id> | --from-chat <chat-id>], draft <run-id> remove <id>
//                              bin/whooper-draft: changes the drafts and prints them; add puts a
//                              comment on a line of the diff, the user's own or, with --from-ask or
//                              --from-chat, an Ask answer's; remove deletes an added comment
//   ask <run-id> <question> (--quote <text> --from <where> | --thread <n>)? --json
//                              bin/whooper-ask: the Ask panel's question, about selected text or a
//                              follow-up in conversation n, and Ask why on a failed or waiting
//                              review; prints {chat, state}: the Ask conversation on
//                              eevee-chat it started (AskChat), or the saved Ask from an
//                              older Whooper
//   ask <run-id> --chat <id> (<message> | --stop | --steer <text> | --steer-queued <qid> |
//   --queue-edit <qid> <text> | --queue-remove <qid> | --queue-resume)
//                              bin/whooper-ask: what AgentChat does to an Ask conversation on
//                              eevee-chat: a message runs now or queues behind the running turn
//   answer-approval <run-id> <request> <option> --chat <id> [--guide <text>] [--answer <text>]...
//                              bin/whooper approval, after Prompting Time's confirmation: answers
//                              what an Ask conversation's agent asks
//   ask <run-id> --retry <n> --json
//                              bin/whooper-ask: asks ask n again in place, after it was interrupted,
//                              stopped, or failed; prints the saved Ask
//   ask <run-id> --stop <n> --json
//                              bin/whooper-ask: stops ask n while its agent answers, keeping its
//                              answer so far and steps; prints the saved Ask, stopped
//   ask <run-id> --resume <n> --json
//                              bin/whooper-ask: starts ask n's stalled agent again in its session,
//                              keeping its answer so far and steps; prints the saved Ask
//   submit <run-id> [--approve-anyway] [--allow-mentions] [--with-fixes]
//                              bin/whooper-submit, after Prompting Time's confirmation; with
//                              --with-fixes, it pushes the included fixes to the PR's branch first
//   review-message <run-id>    bin/whooper review-message show: the posted review's message as
//                              GitHub has it now, a PostedMessage, before the user edits it
//   edit-review-message <run-id> --was <sha256> <text>
//                              bin/whooper review-message edit, after Prompting Time's confirmation:
//                              replaces the posted review's message on GitHub; exit 13 when GitHub's
//                              message changed since review-message printed was; refuses an empty
//                              text and a review GitHub has without a message, which GitHub can't
//                              add one to
//   comment-on-pr <run-id> <text>
//                              bin/whooper review-message comment, after Prompting Time's
//                              confirmation: posts the text as a comment on the PR, in place of a
//                              message for a review submitted without one
//   stop <run-id>              bin/whooper stop: stops a stalled review; the next round retries
//                              it, as any failed review, until 3 reviews failed at its head
//   park <run-id> [--undo], remove <run-id> [--undo], retry <run-id>
//                              bin/whooper park, bin/whooper-remove, bin/whooper-rerun (retry is
//                              Rerun's action, under its name from before the rename), which queue a
//                              review and ask whooper run to start it now, and print how it starts:
//                              "started …", or "queued …; it starts when a review finishes (2 ahead)",
//                              "…; Whooper is paused, …", and the like; for several
//                              reviews, --item <run-id> for each instead of the run ID, which prints
//                              a BatchResults
//   request <text> [--queue [--pick <owner/repo#n>]...]
//                              bin/whooper request: the PRs the text names and the rest of their
//                              stacks, a RequestResult; with --queue, queues reviews of the picked ones
//                              and asks whooper run to start them now
//   check                      bin/whooper check: asks whooper run for a whole round now, whatever the
//                              hours and a pause, and prints what it started once it started the
//                              reviews that may start, such as "2 reviews started, 1 queued until its
//                              PR settles", or, while a round runs its reviews, which checks beside
//                              them, "Checked while a round runs: …"; status's round.step says how
//                              far the round, or its check, got meanwhile
//   start-now <run-id>         bin/whooper start: starts the re-review or follow-up queued for the
//                              review's PR now, and prints how it starts, as retry's line does
//   sync --run <run-id>        bin/whooper sync --run: reads only that review's PR's head now, as the
//                              page does when the review opens, and saves it as a sync would; prints a
//                              HeadCheck
//   pause, resume              bin/whooper-pause, bin/whooper-resume
//   get-settings               bin/whooper-settings get: the settings, for the Settings tab
//   save-settings <json>       bin/whooper-settings set: saves the changed settings, or refuses why

import type { ChatState } from "solid-ditto/chat";

export const PROTOCOL_VERSION = 2;

export type RoundStep = "sync" | "fetch" | "poll" | "start" | "reviews";

/** What stopped a review: scope all for a cause that stops every review, such as Docker not running,
 * and pr for one that stops only its PR's. */
export interface Cause {
  id: string;
  summary: string;
  scope: "all" | "pr";
}

/** `bin/whooper-status`; its header describes each field. */
export interface WhooperStatus {
  paused: boolean;
  next_round: string | null;
  round: {
    running: boolean;
    started_at: string | null;
    /** How far the running round got: it syncs, fetches the review requests, polls Slack, starts
     * reviews, then runs them once it started those that may start now. A Whooper from before steps
     * leaves it out. */
    step?: RoundStep | null;
    reviewing: string[];
  };
  /** The reviews that start soon, in the order they start. An older Whooper leaves it out. */
  queued?: QueuedReview[];
  last_round: {
    started_at: string;
    ended_at: string;
    result: "done" | "poll_failed" | "interrupted";
    selected: number | null;
    /** rebased: the review found its head only rebased, so the PR's newest review carried to it. */
    reviews: { pr: string; outcome: "reviewed" | "failed" | "interrupted" | "waiting" | "not_reviewed" | "rebased" }[];
  } | null;
  /** The last sync, without its PRs, or null before the first, and how many PRs a sync would ask
   * GitHub about now. An older Whooper leaves it out. */
  sync?: { last: Omit<SyncResult, "prs"> | null; to_ask: number };
  /** What stops every review now, or null; since is null for no_github_login, which no review hit. */
  blocked: (Cause & { scope: "all"; since: string | null; waiting: number }) | null;
  /** The home folder, which local work's checkout path shows as ~, such as ~/code/widgets; null when
   * HOME is unset or empty. An older Whooper leaves it out. */
  home?: string | null;
  /** The review runs that started in the last 30 days, newest first. */
  reviews: {
    run_id: string;
    /** <owner>/<repo> */
    repo: string | null;
    /** The PR's number; null for a review of local work, which local says. */
    pr: number | null;
    /** For a review of work in one of the user's checkouts (whooper review-local-work), the checkout,
     * its branch, and whether the review took in uncommitted changes; absent for a PR's review. */
    local?: LocalWork | null;
    /** The provider the review ran on, as run.json's place names it once the review starts there,
     * such as "coreweave"; null for a review that ran on this Mac. An older Whooper leaves it out. */
    provider?: string | null;
    title: string | null;
    author: string | null;
    /** The lines the run's diff.patch adds and removes and the files it changes, null before the run
     * fetched it. An older Whooper leaves them out. */
    additions?: number | null;
    deletions?: number | null;
    changed_files?: number | null;
    url: string | null;
    started_at: string;
    ended_at: string | null;
    /** not_reviewed when GitHub merged or closed the PR before the review got its commits; an older
     * Whooper never says it. */
    outcome: "running" | "waiting" | "reviewed" | "failed" | "not_reviewed";
    /** For a not_reviewed review, what its row says, such as "Merged before the review started ·
     * nothing to review"; else null. An older Whooper leaves it out. */
    nothing_to_review?: string | null;
    verdict: Verdict | null;
    /** Why the verdict is what it is, as the review's verdict banner says it: the overview's reason,
     * else findings.json's; null without findings. An older Whooper leaves it out. */
    verdict_reason?: string | null;
    skipped: boolean;
    /** The findings the review itself drafted; a re-review's carried drafts are carried_drafts. */
    findings: number;
    /** The drafts carried in from the PR's earlier reviews that still apply: each carried comment the
     * drafts include, as whooper draft lists them. An older Whooper leaves it out. */
    carried_drafts?: number;
    safe_to_approve: boolean;
    /** A running review's progress, else null; an older Whooper leaves it out. */
    progress?: Progress | null;
    /** The user's review on GitHub and its decision now, as Decision says; null before a submit. */
    submitted: { event: Decision; at: string } | null;
    needs_you: boolean;
    cause: Cause | null;
    head_sha: string | null;
    pr_head_sha: string | null;
    /** "parked" while the user parked the review's PR (whooper park); "done" or "removed" while the user
     * marked it done (whooper done) or took it off the lists (whooper remove) at this review's head; else
     * null. */
    hold: "parked" | "done" | "removed" | null;
    removed_by_user: boolean;
    /** The PR's state as the last sync read it, or null. */
    pr_state?: "open" | "merged" | "closed" | null;
    /** How many commits the PR has after this review's head, by the last sync, or null. */
    new_commits?: number | null;
    /** rebased.json: the newer head of the PR a rebase that changed no code carried this review to, which
     * Submit posts on, else null. An older Whooper leaves it out. */
    rebased?: Rebased | null;
    /** When whooper-rerun queued another review of the PR, while this is the PR's newest review and
     * that review has not started; else null. An older Whooper leaves it out. */
    rerun_queued_at?: string | null;
    /** Whether the round that runs now runs that queued review, rather than the next round. */
    rerun_runs_now?: boolean;
    /** How that queued review starts: starting, within moments; waits in the running round's queue
     * for a review to finish, behind rerun_ahead others; paused; or stopped while whooper run isn't
     * running. Null without a queued review; an older Whooper leaves them out. */
    rerun_start?: UserStart | null;
    rerun_ahead?: number | null;
    /** How its row words that, such as "Rerun starting…" or "Rerun queued · 2 ahead"; null without a
     * queued review. An older Whooper leaves it out. */
    rerun_words?: string | null;
    /** Whether whooper request queued that review, which its item's line says with its place in the
     * stack. An older Whooper leaves it out. */
    rerun_requested?: boolean;
    /** Where that requested review's PR sits in its stack, such as "2 of 4 in stack", or null. */
    stack_words?: string | null;
    /** Whether Review anyway queued that review, a full review the agent may not skip. An older
     * Whooper leaves it out. */
    rerun_forced?: boolean;
    /** Why the review agent declined to review the PR, for a review in Not reviewed; else null. An
     * older Whooper leaves it out. */
    not_reviewed_reason?: string | null;
    /** For a failed review with a known head, whether a later round reviews the PR again on its own:
     * next_round, head_sha, the head that review takes, or this review's when none comes, and
     * failures, how many reviews failed at that head, of the max_failures select allows. Else null.
     * An older Whooper leaves it out. */
    retry?: { next_round: boolean; head_sha: string; failures: number; max_failures: number } | null;
    /** For a PR's newest review, the re-review or follow-up the recheck list holds for its PR at a
     * newer head, such as one a sync queued after new commits, until it starts; else null. An older
     * Whooper leaves it out. */
    next_review?: NextReview | null;
    /** Where the PR sits in a stack of two or more of the PRs its list shows, for a PR's newest
     * review; else null. An older Whooper leaves it out. */
    stack?: ListStack | null;
  }[];
  /** How many rounds started on each of the last 15 local days, oldest first and today last, by how
   * they ended: date is the local day, such as 2031-07-30. An older Whooper leaves it out. */
  rounds_by_day?: { date: string; done: number; poll_failed: number; interrupted: number; skipped: number }[];
  /** Teardown scripts that failed or ran over their limit, newest first, which the Processes tab lists
   * from `processes`.
   * An older Whooper leaves it out. */
  cleanups?: FailedCleanup[];
  /** How many items the Processes tab lists as stuck, which its sidebar count shows. An older Whooper
   * leaves it out. */
  stuck?: number;
  // Prompting Time's status format 2 (schemas/prompting-time-status.json), beside format 1.
  format: 2;
  /** Whooper's row in Prompting Time, such as "Running · next poll 3:45 PM". */
  agent: { words: string; dot: Dot };
  /** Each cause that stops every review. */
  blockers: { id: string; title: string; dot: Dot; route: string; action?: string }[];
  /** The newest review of each PR the user did not remove, at most 50, current before finished. */
  items: StatusItem[];
  truncated: boolean;
}

/** A teardown script that failed after a review's session or an Ask conversation (src/cleanups.rs):
 * its ID, which `cleanup` takes, the review's or conversation's repo, PR, and run, the script, the
 * checkout folder it ran for, its log and that log's last lines, why it failed, and when. */
export interface FailedCleanup {
  id: string;
  kind: "review" | "ask";
  repo: string;
  pr: number | null;
  run_id: string;
  script: string;
  folder: string;
  log: string;
  log_tail: string;
  why: string;
  at: string;
}

/** `bin/whooper processes --json` (src/processes.rs), which the Processes tab shows: what waits on the
 * user, the Whooper processes that run, and what stopped reviews left behind. */
export interface Processes {
  /** Newest first. */
  stuck: StuckItem[];
  /** whooper run, then its round, then the rest, oldest first. */
  running: RunningItem[];
  left_behind: LeftItem[];
}

/** Work that waits on the user: a review whose fixes pushed but whose post failed (unposted), a
 * teardown script that failed or that no process will run (pending_teardown), or a running review
 * that shows no progress (stalled). Its ID is the kind and what it names, such as "unposted:<run>",
 * "cleanup:<id>", "pending:<folder>", or "stalled:<run>". */
export interface StuckItem {
  id: string;
  kind: "unposted" | "failed_teardown" | "pending_teardown" | "stalled";
  title: string;
  detail: string;
  at: string;
  run_id?: string;
  repo?: string | null;
  pr?: number | null;
  /** For unposted: whether its PR is still open, so Post review… may show. */
  pr_open?: boolean;
  /** For failed_teardown: the failed cleanup, as status's cleanups has it. */
  cleanup?: FailedCleanup;
}

/** A live Whooper process: what it is, its ID ("run", "round", "review:<run>", "ask:<run>/<n>",
 * "host:<run>/<thread>", "keeper:<sandbox>", or "pid:<pid>"), what it does, and since when. A
 * helper says when it ends on its own in `ends`, and `place` names the provider it works on. */
export interface RunningItem {
  id: string;
  kind: "run" | "round" | "sync" | "review" | "ask" | "fix" | "host" | "keeper" | "reaper" | "teardown_watcher" | "sandbox_run";
  title: string;
  detail: string;
  pid?: number;
  started_at: string;
  run_id?: string;
  ends?: string;
  place?: string;
}

/** What a stopped review left that a round's sweep removes, with its size when it is on disk. */
export interface LeftItem {
  id: string;
  kind: "lock" | "folder" | "marker" | "sandbox_record";
  title: string;
  bytes?: number;
}

/** A dot of status format 2: error red, attention orange, success green, running uncolored, idle none. */
export type Dot = "error" | "attention" | "success" | "running" | "idle";

/** A PR's place in a stack of one list, Reviews' or Past reviews', among the list's PRs and those of
 * the stacks its reviews saved: id, the bottom PR's owner/repo#123, the same for each of the stack's
 * PRs; position and size, bottom first; parent and children as owner/repo#123; and bottom_base_ref,
 * the branch the bottom PR merges into, such as main. */
export interface ListStack {
  id: string;
  position: number;
  size: number;
  parent: string | null;
  children: string[];
  bottom_base_ref: string;
}

/** One review in status format 2, in one of the groups prompting-time-plugin.json declares. */
export interface StatusItem {
  id: string;
  group: string;
  title: string;
  detail?: string | null;
  dot: Dot;
  project?: string | null;
  updated_at: string;
  /** /reviews/<run-id> */
  route: string;
  actions?: string[];
  /** For a running review, the part of detail its progress gave, "Agent since 3:42", which the page
   * replaces with words that change by the second (progressWords). An older Whooper leaves it out. */
  progress_words?: string | null;
}

/** What the watchdog of a running review, or of an ask being answered, says (src/watch.rs): its step,
 * by name and in words; when that step started; the command it waits on, if any; the newest line the
 * step printed, for a step whose output Whooper reads as it runs, as a setup's on a provider; its newest activity;
 * whether it shows none since stalled_since, for stall_minutes or more; whether the Mac is offline
 * meanwhile; and when and why the watchdog started the agent again. Times are ISO 8601 in UTC. */
export interface Progress {
  phase: string;
  label: string;
  phase_started_at: string;
  command: string | null;
  /** An older Whooper leaves it out. */
  last_output?: string | null;
  /** The provider's name, as "coreweave", while the step waits on the provider's own process, whose
   * command says nothing of the step; else null. An older Whooper leaves it out. */
  provider?: string | null;
  last_activity_at: string;
  stall_minutes: number;
  stalled_since: string | null;
  offline: boolean;
  recoveries: { at: string; why: string }[];
  recoveries_left: number;
  /** A running review's approvals its agent waits on, at [agents.<agent>] review_level ask or at auto
   * on Devin, oldest first (src/approvals.rs), which whooper-status adds; an ask's progress and an
   * older Whooper leave it out. */
  approvals?: Approval[];
}

/** One approval a review's agent, or its fix agent, waits on: Whooper's id for it, what the agent asks to do, its
 * details when the agent gives any, the options the user picks from, and when it asked, in UTC.
 * `bin/whooper approval <run-id> <id> <option_id>` answers it, and `--guide <text>` with the
 * reject_once option rejects the call and gives the agent text as its next message. */
export interface Approval {
  id: string;
  title: string;
  detail: string | null;
  options: { option_id: string; label: string; kind: "allow_once" | "allow_always" | "reject_once" | "reject_always" }[];
  asked_at: string;
}

/** One review in the reviews of `bin/whooper-status --json`. */
export type StatusReview = WhooperStatus["reviews"][number];

/** One review of `bin/whooper reviews`, its PR's newest run: the fields whooper-status gives it, and
 * its status format 2 item, or null once the user removed it. */
export type ListedReview = StatusReview & { item: StatusItem | null };

/** `bin/whooper reviews [--since <time>]`: one review per PR, its newest run, newest first: each that
 * started since `since`, every one when it is null, and each that started earlier and waits on the
 * user. A PR's older runs are in whooper-status's reviews. */
export interface ReviewList {
  since: string | null;
  reviews: ListedReview[];
  /** The reviews whooper request queued for PRs with no review in the lists yet, until each starts.
   * An older Whooper leaves it out. */
  requests?: QueuedRequest[];
  /** The reviews that start soon, in the order they start, as whooper-status gives them. An older
   * Whooper leaves it out. */
  queued?: QueuedReview[];
  /** Each list's stacks by id, with every PR of each: those the list shows, and from the stacks the
   * reviews saved (stack.json), those it leaves out, as the other list's and those Whooper never
   * reviewed. An older Whooper leaves it out. */
  stacks?: Record<"reviews" | "past", Record<string, ListedStack>>;
  /** The newest review of each PR of those stacks that reviews leaves out, as one from before since
   * that waits on no one, which the stack panel opens. An older Whooper leaves it out. */
  stack_reviews?: ListedReview[];
}

/** One stack of a list, as whooper reviews gives it: prs, bottom first, each with the title and
 * draft its stack.json saved, null for a PR none saved, and the user's own review of it on GitHub,
 * null without one (an older Whooper leaves it out); cut, when the read stopped at 40 PRs. */
export interface ListedStack {
  prs: { repo: string; pr: number; title: string | null; draft: boolean | null; github?: GithubReview | null }[];
  cut: boolean;
}

/** The user's own review of a PR on GitHub, as Whooper last read it: its state; commit, the head it
 * read, null when unknown; head_moved, whether the PR's head moved past that commit since; and
 * new_commits, how many commits came after it by the last sync, null when unknown. */
export interface GithubReview {
  state: "approved" | "commented" | "changes_requested";
  commit: string | null;
  head_moved: boolean;
  new_commits: number | null;
}

/** How a review the user queued starts (see rerun_start). */
export type UserStart = "starting" | "waits" | "paused" | "stopped";

/** One review whooper request queued for a PR with no review in the lists: never reviewed, or its
 * newest review removed. */
export interface QueuedRequest {
  repo: string;
  pr: number;
  title: string | null;
  author: string | null;
  /** The PR's size as GitHub gave it when whooper request read it, null for a request an older
   * Whooper queued, and left out by an older Whooper. */
  additions?: number | null;
  deletions?: number | null;
  changed_files?: number | null;
  url: string;
  head_sha: string;
  queued_at: string | null;
  /** Whether the round that runs now runs it, rather than the next round. */
  runs_now: boolean;
  /** How it starts, as rerun_start, and how its row words that, "Review starting…". An older Whooper
   * leaves them out. */
  start?: UserStart;
  ahead?: number;
  words?: string;
  /** Where the PR sits in a stack among the PRs the Reviews list shows, or null. */
  stack: ListStack | null;
  /** Its place in the stack the request read, such as "2 of 4 in stack", or null outside a stack. */
  stack_words: string | null;
  /** Its section: reviewing, or parked while the user parked its PR, which shows no other row then.
   * An older Whooper leaves it out, and lists no parked request. */
  group?: "reviewing" | "parked";
  /** What its row offers, as status format 2 names them: park and unqueue in Reviewing, retry in
   * Parked, where park --undo unparks it. An older Whooper leaves them out. */
  actions?: string[];
}

/** One PR of `bin/whooper request`: what GitHub says of it, its place in its stack, bottom first, and
 * whether --queue can queue it, with why not in notes. */
export interface RequestedPr {
  repo: string;
  pr: number;
  url: string;
  title: string;
  author: string | null;
  state: "open" | "merged" | "closed";
  draft: boolean;
  base_ref: string;
  head_ref: string;
  head_sha: string;
  /** The lines the PR adds and removes and the files it changes, as GitHub gave them, or null. An
   * older Whooper leaves them out. */
  additions?: number | null;
  deletions?: number | null;
  changed_files?: number | null;
  stack: { id: number; position: number; size: number; parent: string | null; children: string[]; base_sha: string | null };
  reviewed_at_head: boolean;
  queueable: boolean;
  /** What --queue queues without --pick: queueable, not reviewed at its head, not already queued. */
  selected: boolean;
  notes: string[];
  /** With --queue, whether it queued this PR; else null. */
  queued: boolean | null;
  /** With --queue, for a PR it queued, how its review starts, which whooper request asks whooper run
   * to do now: started; waits in the running round's queue behind `ahead` others; paused; stopped
   * while whooper run isn't running; or pending, neither yet. An older Whooper leaves them out. */
  start?: "started" | "waits" | "paused" | "stopped" | "pending";
  ahead?: number | null;
}

/** What `bin/whooper request` prints: the PRs in stack order, whether the text's references or the
 * agent named them, notes on what it could not read, and with --queue how many it queued. */
export interface RequestResult {
  format: 1;
  text: string;
  resolved_by: "refs" | "agent";
  prs: RequestedPr[];
  notes: string[];
  queued?: number;
  /** With --queue, how many of the queued reviews started at once. An older Whooper leaves it out. */
  started?: number;
}

/** A review that starts soon: one the running round's queue holds, in its order, then one the recheck
 * list holds for a later round, such as a follow-up or re-review a sync queued, a failed review's
 * retry, or a rerun the user asked for, whatever the PR's newest review shows, a removed one too. */
export interface QueuedReview {
  repo: string;
  pr: number;
  kind: "follow-up" | "re-review" | "rerun" | "full review" | "requested review" | "retry" | "first review";
  head_sha: string;
  /** The PR's title and author as its newest review, or the request that queued it, saved them, or null. */
  title: string | null;
  author: string | null;
  url: string;
  reason: string | null;
  /** The PR's newest review, which Start now (start-now) names, or null for a PR Whooper never reviewed. */
  run_id: string | null;
  /** Which round starts it: the running round's queue holds it, or the next round takes it. A move in
   * the queue (queue-move) keeps it in that round, except that a next round's review moved next to one
   * of the running round's joins that round, unless something holds it back. An older Whooper leaves
   * it out. */
  when?: "this-round" | "next-round";
  /** How it starts, as NextReview's start; ahead counts the reviews before it in the running round's queue. */
  start: UserStart | "scheduled" | "settles";
  ahead: number;
  starts_at: string | null;
  /** Its row's line after the PR, such as "follow-up · 2 ahead". */
  words: string;
  /** Whether Start now can start it now. */
  can_start: boolean;
}

/** A re-review or follow-up the recheck list holds for a review's PR (StatusReview's next_review). */
export interface NextReview {
  kind: "re-review" | "follow-up";
  head_sha: string;
  /** How it starts: as a queued rerun does, once the user asked it to start now or the round that runs
   * reviews it; paused; stopped while whooper run isn't running;
   * settles, until starts_at, while a re-review or follow-up a sync queued waits for its PR to have no
   * new activity for [sync] settle_minutes, which Start now skips; else scheduled, at starts_at, the
   * next round's time, or null when unknown. */
  start: UserStart | "scheduled" | "settles";
  ahead: number;
  starts_at: string | null;
  /** How its row words it, such as "re-review queued · starts at 10:00". */
  words: string;
  /** Whether Start now (the start-now action) can start it now. */
  can_start: boolean;
}

/** What `bin/whooper sync` prints and saves in sync/last.json; its README section describes each field. */
export interface SyncResult {
  format: 1;
  started_at: string;
  ended_at: string;
  result: "done" | "partial" | "failed";
  /** Such as "82 merged, 2 closed, 1 with new commits", or why it failed. */
  message: string;
  asked: number;
  calls: number;
  counts: Record<string, number>;
  rate_limit: { limit: number; remaining: number; reset_at: string; cost: number } | null;
  errors: string[];
  prs: { repo: string; pr: number; run_id: string; state: string | null; outcome: string; new_commits: number | null; error: string | null }[];
  /** What a sync the user ran started of the queued reviews, which last.json leaves out: words, such
   * as "started 2 re-reviews" or "1 re-review queued (Whooper is paused)", or null for none. An older
   * Whooper leaves it out. */
  start?: { words: string | null };
}

/** What park, remove, and retry print given --item for several reviews: each one's line, or why it refused. */
export interface BatchResults {
  format: 1;
  results: ({ item: string; result: string } | { item: string; error: string })[];
}

/** One day in the rounds_by_day of `bin/whooper-status --json`. */
export type RoundsOfDay = NonNullable<WhooperStatus["rounds_by_day"]>[number];

/** What a review carries to a newer head of its PR when a rebase changed none of the PR's code. */
export interface Rebased {
  head_sha: string;
  reviewed_head: string | null;
  merge_base: string;
  at: string;
  /** The command that found the rebase; review when whooper-review found it as a review the user asked
   * for started. */
  by: "select" | "sync" | "review";
  /** Each hunk whose unchanged lines the base changed, at its first line at the new head; no finding
   * or added comment sits in one. Empty or left out when the rebase changed nothing. */
  beside?: { path: string; line: number }[];
}

/** One edit of the posted review's message made from Whooper, from submit.json's message_edits:
 * when, GitHub's message before, and the new one. */
export interface MessageEdit {
  at: string;
  old: string;
  new: string;
}

/** One comment posted on the PR from Whooper for a review submitted without a message, from
 * submit.json's added_comments: when, its text, and its address on GitHub. */
export interface PrComment {
  at: string;
  body: string;
  url: string;
}

/** The decision of the user's review on GitHub now: the event whooper-submit posted, COMMENT or
 * APPROVE, or since the newest change made from Whooper (DecisionChange): APPROVE, REQUEST_CHANGES (an
 * approval withdrawn by requesting changes), or DISMISSED (an approval withdrawn by dismissing it). */
export type Decision = "APPROVE" | "COMMENT" | "REQUEST_CHANGES" | "DISMISSED";

/** One change of the posted review's decision made from Whooper, from submit.json's decision_changes,
 * since GitHub can't change a submitted review's state: approve posted a new review that approves;
 * dismiss dismissed the approval; request_changes posted a review that requests changes, which
 * replaces the approval, after GitHub refused the dismissal for dismiss_refused. review_id and url
 * name the review it posted or dismissed, commit_id the commit that review is on. */
export interface DecisionChange {
  at: string;
  from: Decision;
  to: Exclude<Decision, "COMMENT">;
  method: "approve" | "dismiss" | "request_changes";
  review_id: number;
  url: string;
  commit_id: string | null;
  message: string;
  dismiss_refused?: string;
}

/** `bin/whooper review-decision show <run-id>`: the posted review's decision now, the button the page
 * offers for it, the commit the posted review was on, the PR's head on GitHub now, which an approval
 * approves, whether they differ, and the changes made from Whooper. */
export interface ReviewDecision {
  run_id: string;
  review_id: number;
  url: string;
  decision: Decision;
  offers: "approve" | "withdraw";
  reviewed_commit: string;
  pr_head: string;
  head_moved: boolean;
  changes: DecisionChange[];
}

/** submit.json once whooper-submit posted: the request it posted (event, message, and commit), GitHub's
 * answer, null when it posted only thread replies, the edits of the message since, the comments
 * posted on the PR in place of a message, and the changes of its decision, each oldest first; a
 * review submitted before edits, comments, or changes has none. */
export interface Submitted {
  status: "posted" | "posting";
  request?: { event?: "APPROVE" | "COMMENT"; body?: string; commit_id?: string };
  response?: { id?: number; html_url?: string; submitted_at?: string } | null;
  message_edits?: MessageEdit[];
  added_comments?: PrComment[];
  decision_changes?: DecisionChange[];
}

/** `bin/whooper review-message show <run-id>`: the posted review as GitHub has it now: its message
 * (body), the one Whooper last set (posted), whether someone changed it on GitHub since, the
 * SHA-256 of GitHub's message that edit-review-message's --was takes (was), and the edits made from
 * Whooper. */
export interface PostedMessage {
  run_id: string;
  review_id: number;
  url: string;
  event: "APPROVE" | "COMMENT";
  state: string;
  body: string;
  posted: string;
  changed_on_github: boolean;
  was: string;
  edits: MessageEdit[];
}

/** run.json's scope: whether the review read only what changed since since_head, the head of the PR's
 * earlier review it builds on, null when it has none, and else why it read the whole PR, such as "the
 * reviewed head is gone" (src/rereview.rs). A replay, local work, a reply check, and a review by an older
 * Whooper have none. */
export interface ReviewScope {
  incremental: boolean;
  since_head: string | null;
  reason: string | null;
}

/** `bin/whooper-show <run-id>`; its header describes each field. */
/** One step of a review, as activity.jsonl lists it (src/activity.rs), such as Setup or Agent: its
 * status, when it started and ended in Unix seconds, what it found, such as "12 of 40 changed lines
 * untested", and its newest 300 lines, such as one per tool call of the agent. */
export interface ActivityStep {
  step: string;
  label: string;
  /** failed also for a step the review ended in, as when it was stopped. */
  status: "running" | "done" | "failed" | "skipped";
  started_at: number | null;
  /** null while it runs. */
  ended_at: number | null;
  summary: string | null;
  /** Text from the agent's stream among them, which the page shows as text. */
  lines: { at: number | null; line: string }[];
}

export interface Shown {
  run_id: string;
  /** run.json, or null when whooper-review stopped before it wrote the file. */
  /** The review's work item (run.json). base_change, when the round found the PR's base changed on
   * GitHub since the review was queued, as after its parent PR merged, holds the note the review page
   * shows, such as "Base changed since queued: #4510 merged, now based on master"; an older Whooper
   * leaves it out. environment_generated, when the review on a provider wrote its repo's environment
   * file, holds the note the review page shows, such as "Generated an environment for owner/repo: check
   * it, <path>. ..."; an older Whooper leaves it out. A review of local work has local and no pr. */
  run: { repo: string; pr?: number; head_sha?: string; agent?: string; base_change?: { note: string } | null; environment_generated?: { note: string; path: string } | null; local?: LocalWork | null; scope?: ReviewScope } | null;
  title: string | null;
  author: string | null;
  /** not_reviewed when GitHub merged or closed the PR before the review got its commits. */
  outcome: "running" | "waiting" | "reviewed" | "failed" | "not_reviewed";
  /** For a not_reviewed review, what it says, such as "Merged before the review started · nothing to
   * review"; else null. An older Whooper leaves it out. */
  nothing_to_review?: string | null;
  findings: FindingsResult | null;
  safe_to_approve: boolean;
  drafts: Drafts | null;
  diff: string | null;
  /** failure.txt, the reason whooper-review gave when it stopped the review. */
  failure: string | null;
  /** The run directory's log of the step the review failed at, such as setup.log with everything the
   * repo's setup script printed, whose last lines end failure; null when it has none. */
  failure_log: string | null;
  /** whooper-ask's answers, oldest first. */
  asks: Ask[];
  /** The follow-ups the Ask panel queued in each conversation, oldest first, by the number of the ask
   * that started it, from asks/queue.json; an older Whooper leaves it out. */
  ask_queue?: Record<string, string[]>;
  /** The review's Ask conversations on eevee-chat (src/ask_chat.rs), oldest first: each one the user
   * started; an older Whooper leaves it out. */
  chats?: AskChat[];
  /** The agents' captures of what the change does (whooper capture), oldest first; an older Whooper
   * leaves it out. */
  captures?: Capture[];
  /** The fixes made for the review's comments (whooper fixes); an older Whooper leaves it out. */
  fixes?: Fixes;
  /** The review's steps, in the order they started; an older Whooper, and a review from before
   * activity.jsonl, leave none. Given while the review runs or once it failed: one that ended with
   * findings or with nothing to review leaves them and setup_tail out, for show-review --activity. */
  activity?: ActivityStep[];
  /** The last 40 lines of setup.log, the Setup step's log, or null without one. */
  setup_tail?: string | null;
  /** submit.json once whooper-submit posted. */
  submitted: Submitted | null;
  /** Whether the user, the login Whooper posts as, wrote the PR. GitHub refuses an approval of one's
   * own PR, so the page offers only Comment on it. An older Whooper leaves it out. */
  own_pr?: boolean;
  /** A submit that pushed its fixes and then failed to post the review, so submit.json still says
   * posting and no submit pushes them again: what it pushed, and GitHub's answer, error, null from a
   * Whooper before it saved one. null for any other review; an older Whooper leaves it out. */
  unposted?: { fixes: unknown; error: string | null } | null;
  cause: Cause | null;
  head_sha: string | null;
  /** rebased.json, with where each finding and added comment sits at the new head by ID, or null for
   * one whose line has no place there; null when no rebase carried the review. */
  rebased?: (Rebased & { lines: Record<string, { path: string; side: "LEFT" | "RIGHT"; line: number } | null> }) | null;
  /** "parked" while the user parked the review's PR (whooper park); "done" or "removed" while the user
   * marked it done (whooper done) or took it off the lists (whooper remove) at this review's head; else
   * null. */
  hold: "parked" | "done" | "removed" | null;
  removed_by_user: boolean;
  overview: Overview | null;
  /** Each part of overview.json Whooper left out or trimmed; left out by an older Whooper. */
  overview_problems?: OverviewProblem[];
  /** Why Whooper dropped the whole overview, when it did; left out by an older Whooper. */
  overview_dropped?: string | null;
  /** Each candidate in findings.json's dropped that Whooper skipped, and why; left out by an older
   * Whooper. */
  dropped_problems?: OverviewProblem[];
  commits_since_review: CommitSinceReview[] | null;
  /** What the commits since the review change of it, while Whooper saved that at the PR's newest head;
   * null otherwise, and left out by an older Whooper. */
  since_impact?: SinceImpact | null;
  co_change: CoChange[];
  connections: Connections | null;
  test_gaps: TestGaps | null;
  examples: Examples | null;
  /** places.patch: the diff of the files the overview's places name, with 6 unchanged lines around
   * each change where diff.patch has 3; null while the review runs and for a review from before
   * whooper-review saved it, and left out by an older Whooper. */
  places_patch?: string | null;
  /** places-rewrite.json: the rewrite of the review's places in plain words, while it runs and after;
   * null when its places were never rewritten, and left out by an older Whooper. */
  places_rewrite?: PlacesRewrite | null;
  /** explain.json: the writing of the review's About this PR, while it runs and after; null when
   * never asked for, and left out by an older Whooper. */
  explain?: ExplainRecord | null;
  /** code-explain/*.json: the explanations of changed functions the page asked for, oldest first; left
   * out by an older Whooper. */
  code_explains?: CodeExplainRecord[];
  /** The PR's description as the last read of its details found it, else as the review's github.json
   * holds it; null when neither has one, and left out by an older Whooper. */
  description?: string | null;
  /** The same description as GitHub draws it, as HTML, with each image's address replaced by
   * whooper-image:<n>; null when Whooper saved none for this description, and left out by an older
   * Whooper. It is GitHub's sanitized HTML, which the page still sanitizes again as it draws it. */
  description_html?: string | null;
  /** For each image n of description_html, its type when Whooper saved it, which whooper show
   * --image n reads, or why it didn't. */
  description_images?: DescriptionImage[];
  /** pr-details.json without the body: the PR's labels, branches, reviewers, and CI checks as Whooper
   * last read them; null before the first read, and left out by an older Whooper. */
  pr_details?: PrDetails | null;
  /** stack.json, the PR's stack, which the walkthrough's stack map draws; null before Whooper read
   * one, and left out by an older Whooper. */
  stack?: SavedStack | null;
  /** follow-up.json, for a follow-up review: the comments the user posted that it checks; null for
   * any other review, and left out by an older Whooper. */
  follow_up?: FollowUp | null;
  /** sessions.json, for a review with several sessions of its agent: which sessions found each
   * comment, the disputed ones and their checks, and each other session's overview, examples, and
   * places; null for a review with one session, and left out by an older Whooper. */
  sessions?: SessionsRecord | null;
}

/** How one session of a review's agent ended, and, for each session but the one shown, its own
 * overview, examples, and places.patch, which the page's session switch shows. */
export interface SessionSummary {
  n: number;
  status: "reviewed" | "skipped" | "failed";
  verdict: Verdict | null;
  reason: string | null;
  findings: number;
  failure: string | null;
  overview?: Overview | null;
  overview_problems?: OverviewProblem[];
  examples?: Examples | null;
  places_patch?: string | null;
}

/** Whether the check session found a disputed comment holds; valid null when it couldn't tell. */
export interface SessionCheck {
  valid: boolean | null;
  evidence: string;
}

/** Which sessions found one comment, and when another session left it out at the same place, why, and
 * what settled it; check is null until a check ends. */
export interface SessionFinding {
  found_by: number[];
  disputed?: { dropped_by: number; drop_id: string; drop_reason: string | null; check: SessionCheck | null };
}

/** sessions.json: how a review's sessions merged. `of` counts the sessions whose findings merged,
 * `count` all of them; `shown` is the session whose overview, walkthrough, and examples the review
 * shows; findings holds the comments in findings.json's findings and dropped the disputed ones a check
 * found don't hold, now among the left-out comments, each by its ID. */
export interface SessionsRecord {
  count: number;
  of: number;
  shown: number;
  sessions: SessionSummary[];
  findings: Record<string, SessionFinding>;
  dropped: Record<string, SessionFinding>;
}

/** follow-up.json: the review a follow-up checks, the head the user posted it on, the head its diff
 * starts at (since_head: the posted head, or a later one a follow-up the user did not post read; left
 * out by an older Whooper), and what it checks. Since rounds, `rounds` lists each review of the user's
 * that is no approval, oldest first, and `items` every round's review message (r1-m, ...) and comments
 * (r1-c1, ...), by the ID the overview's follow_up names them by. A follow-up from before rounds has
 * `comments` (c1, c2, ...) and `review_message` (m) instead, from the newest review alone. */
export interface FollowUp {
  run_id: string;
  reviewed_head: string;
  since_head?: string;
  head_sha: string;
  review_url: string | null;
  message: string;
  rounds?: FollowUpRound[];
  items?: FollowUpItem[];
  comments?: { id: string; url: string | null; path: string; line: number | null; body: string; replies: FollowUpReply[] }[];
  review_message?: { id: "m"; url: string | null; body: string; replies: FollowUpReply[]; body_changed?: boolean | null };
}

/** One review of the user's that a follow-up checks: its number, oldest first from 1, GitHub's ID, its
 * link, when it was posted, and the head it read. */
export type FollowUpRound = { round: number; review_id: number | null; url: string | null; submitted_at: string | null; commit: string | null };

/** One item a follow-up checks: a review message (kind message, ID r<n>-m, whose replies are the
 * comments in the PR's conversation since) or a comment that started a thread (kind comment, ID
 * r<n>-c<k>), with whether GitHub shows its thread resolved (null when unknown), what the newest
 * earlier follow-up said of it (earlier), and whether that settles it: it was fixed, answered, or asks
 * nothing, and nothing changed since, so this follow-up did not check it again. `why` says what
 * unsettled one that was. */
export interface FollowUpItem {
  id: string;
  round: number;
  kind: "message" | "comment";
  github_id: number | null;
  url: string | null;
  path?: string | null;
  line?: number | null;
  body: string;
  replies: FollowUpReply[];
  resolved?: boolean | null;
  outdated?: boolean | null;
  earlier?: { status: FollowUpStatus; summary: string; evidence: string; problem?: string; path?: string | null; line?: number | null; run_id: string; head: string };
  settled?: boolean;
  why?: string;
}

/** A reply in a posted comment's thread, or a comment in the PR's conversation after the review. */
export type FollowUpReply = { author: string; created_at: string; body: string; url: string | null };

/** What a follow-up review says became of one comment the user posted: fixed and answered when the
 * fix or answer holds, fixed_incorrectly and answer_wrong when it doesn't, which an older follow-up
 * never says, for a review message alone (m, r1-m, ...), no_ask when it asks nothing, and for a
 * comment alone, doesnt_hold when the comment itself was wrong, which Whooper drafts a retraction of. */
export type FollowUpStatus = "fixed" | "fixed_incorrectly" | "answered" | "answer_wrong" | "open" | "no_ask" | "doesnt_hold";

/** One image of a PR's description: its type, such as image/png, once Whooper saved it, or why it
 * didn't, such as "GitHub answered HTTP 404". */
export type DescriptionImage = { type: string } | { error: string };

/** whooper show <run-id> --image <n>: the saved image as a data URL, and the saved file's absolute
 * path, which an older Whooper leaves out. */
export interface SavedImage {
  data_url: string;
  path?: string;
}

/** One CI check on a PR's head commit: a check run, such as a GitHub Actions job, or a commit status. */
export interface PrCheck {
  name: string | null;
  /** The GitHub Actions workflow a check run belongs to, such as CI; null for a commit status. */
  workflow: string | null;
  state: "passed" | "failed" | "pending" | "skipped";
  url: string | null;
  /** For a failed check, how it failed, its output's title, and its summary; else null. */
  summary: string | null;
}

/** What whooper details, whooper sync, and whooper review read of a PR for the PR tab. */
export interface PrDetails {
  /** When Whooper read them, as an ISO 8601 time. */
  fetched_at: string;
  /** The PR's head commit the checks ran on. */
  head_sha: string | null;
  labels: string[];
  base_ref: string | null;
  head_ref: string | null;
  /** Each reviewer's latest review, lowercase: approved, changes_requested, commented, or dismissed,
   * and the head it read; an older Whooper leaves commit out. */
  reviewers: { login: string; state: string; commit?: string | null }[];
  /** The users and teams (org/team) asked to review who have not yet. */
  requested_reviewers: string[];
  /** The checks GitHub's status rollup lists, the first 100 of `total`, and the rollup's state. */
  checks: { state: string | null; total: number; items: PrCheck[] };
}

/** What whooper show --file prints: lines start to end of path at the review's head (or merge base),
 * without line endings, and how many lines the file has. Past the file's end, lines is empty. */
export interface FileLines {
  path: string;
  side: "head" | "base";
  commit: string;
  start: number;
  end: number;
  total: number;
  lines: string[];
}

/** The line whooper-submit opens an AI-written comment with, a finding's or an Ask answer's, and the
 * page writes before an Ask answer it adds to the review's message. */
export const VETTED = "AI comment (vetted)";

/** An Ask conversation on eevee-chat, as whooper show --asks lists it: its settings, the line the
 * confirmation of each answer names it by, and the chat in eevee-chat's format 1, which AgentChat draws. */
export interface AskChat {
  /** The chat's id, 32 hex digits, which whooper ask --chat names. */
  id: string;
  run_id: string;
  /** The AI the conversation runs on, such as claude. */
  agent: string;
  /** Text the user selected in the review, and where it sits, which the conversation is about. */
  quote: string | null;
  from: string | null;
  finding: string | null;
  started_at: string;
  /** "Whooper review: owner/repo#123". */
  context: string | null;
  chat: ChatState;
}

/** One of whooper-ask's saved asks, asks/<id>.json, which whooper ask writes as it starts and again
 * when its answer comes or it fails. */
export interface Ask {
  /** Its number, n of asks/<n>.json. */
  id: number;
  /** The number of the ask that started its conversation: its own for a new question, an earlier one's
   * for a follow-up. */
  thread: number;
  question: string;
  finding: string | null;
  /** Text the user selected in the review, and where it sits, such as "Description" or
   * "src/api.go:42"; absent or null for a question about nothing selected. A follow-up has none of its
   * own: its conversation's first ask holds it. */
  quote?: string | null;
  from?: string | null;
  /** asking while whooper ask runs, interrupted once its process is gone without an answer (as when
   * Prompting Time quit), stopped when the user stopped it (Stop), answered, or failed with `error`; an
   * older Whooper leaves it out of what is always an answer. */
  status?: AskStatus;
  /** The answer, once there is one. */
  answer?: string | null;
  /** The answer so far, asks/<id>.partial.md, while the agent writes it or after it was interrupted or
   * failed partway; absent once answered, and for a Devin ask that fell back to `devin -p`, which
   * writes its answer only at the end. */
  partial?: string;
  /** What the agent did so far, one line per tool it called, such as "Reading diff.patch", from
   * asks/<id>.steps.txt, while it asks and after the user stopped it; absent otherwise, and for a
   * Devin ask that fell back to `devin -p`. */
  steps?: string[];
  /** While it asks, what its watchdog says, such as that it stalled; absent otherwise. */
  progress?: Progress;
  /** Why it failed. */
  error?: string | null;
  /** When it started, in UTC; a retry starts it again. */
  started_at?: string;
  /** The AI that answers it, such as codex; left out by an older Whooper. */
  agent?: string;
  /** On the first ask of a conversation whooper swarm started: the angle its agent attacks the PR
   * from, such as "inputs", and that angle's title, such as "Edge-case inputs". */
  swarm?: SwarmAngle | null;
}

/** What stands in for the PR in a review of local work (whooper review-local-work). */
export interface LocalWork {
  path: string;
  branch: string;
  snapshot?: boolean;
  skip?: string[];
}

export interface SwarmAngle {
  angle: string;
  title: string;
}

/** What whooper swarm --json prints: the ask each agent it started is. */
export interface SwarmStarted {
  run_id: string;
  asks: (SwarmAngle & { id: number })[];
}

/** What whooper capture --json prints: the capture it started and the ask that makes it. */
export interface CaptureStarted {
  run_id: string;
  capture: number;
  ask: number;
}

/** What whooper fixes --json prints: the generation it started, its ask, and how many comments it fixes. */
export interface FixesStarted {
  run_id: string;
  fixes: number;
  ask: number;
  comments: number;
}

/** One run of the fix agent (whooper fixes): fixing until Whooper read its fixes.json, then done, or
 * failed with why; dropped lists the entries Whooper dropped and why, and approvals those a fixing
 * agent waits on at [agents.<agent>] fixes_level ask, oldest first, which an older Whooper leaves out. */
export interface FixJob {
  id: number;
  ask: number;
  status: "fixing" | "done" | "failed";
  problem: string | null;
  dropped?: string[] | null;
  approvals?: Approval[];
}

/** The newest fix of one comment, as the fix agent listed it in fixes.json (schemas/fixes.json), with
 * what Whooper found: its patch, whether it applies alone on the head, the fixes it depends on, whether
 * the comment's text changed since (stale), whether submitting with fixes committed pushes it
 * (included), and, for one a re-review carried from the PR's earlier review because it still applies
 * on the new head, the run, generation, and comment there it came from (carried_from). */
export interface Fix {
  comment: string;
  status: "fixed" | "declined" | "doesnt_hold";
  reason: string;
  commit: string | null;
  tests_run?: string[];
  patch: string | null;
  applies_alone: boolean | null;
  depends_on: string[] | null;
  stale: boolean;
  included: boolean;
  generation: number;
  /** An older Whooper leaves it out. */
  carried_from?: { run_id: string; generation: number; comment: string } | null;
}

/** Whether the fix of comment id, among fixes by comment ID, is included, as fix_included in
 * src/fixes.rs decides it: the drafts' choice (fix_included), else whether it is fixed, current, and
 * either applies alone or depends only on fixes included by this same rule whose comments the drafts
 * include too, as fixes::included pushes them. The page applies it to the
 * drafts it holds, so a draft write's reply shows at once; through holds the fixes whose dependencies
 * are being decided, so a cycle includes none of them. */
export function fixIncluded(fixes: Record<string, Fix>, choices: Drafts["findings"], id: string, through: string[] = []): boolean {
  const choice = choices[id]?.fix_included;
  if (typeof choice === "boolean") return choice;
  const fix = fixes[id];
  if (fix?.status !== "fixed" || fix.stale !== false || through.includes(id)) return false;
  if (fix.applies_alone === true) return true;
  const needs = fix.depends_on ?? [];
  return needs.length > 0 && needs.every((need) => choices[need]?.included && fixIncluded(fixes, choices, need, [...through, id]));
}

/** A review's fixes: each run of the fix agent, oldest first, and the newest fix of each comment by ID. */
export interface Fixes {
  jobs: FixJob[];
  comments: Record<string, Fix>;
}

/** A red box around a region that differs, in a screenshot's pixels. */
export interface CaptureBox {
  x: number;
  y: number;
  width: number;
  height: number;
}

/** One frame of a capture: the same scenario at the merge base and at the head, as capture.json
 * lists it (schemas/capture.json), with what Whooper found differs between its sides, or the problem
 * that keeps it from showing. */
export interface CaptureFrame {
  title: string;
  kind: "image" | "text";
  /** The side's file in the capture's folder, or null when the scenario does not exist on that side. */
  base: string | null;
  head: string | null;
  how: string;
  note?: string;
  problem: string | null;
  /** For a screenshot: each side's size, and the boxes around what differs. */
  base_size?: { width: number; height: number } | null;
  head_size?: { width: number; height: number } | null;
  boxes?: CaptureBox[];
  /** For text: the lines, counted from 0, that differ on each side. */
  base_changed?: number[];
  head_changed?: number[];
}

/** A capture of what the change does (whooper capture): capturing while its ask runs, then captured
 * with its frames, not_showable when running code shows nothing the change does, or failed with why. */
export interface Capture {
  id: number;
  ask: number;
  status: "capturing" | "captured" | "not_showable" | "failed";
  summary: string | null;
  frames: CaptureFrame[];
  problem: string | null;
}

/** One side of a capture's frame as whooper show --capture prints it: a screenshot as a data URL, or
 * an output's text, with the file's path. */
export type CaptureSide = { data_url: string; path: string; text?: undefined } | { text: string; path: string; data_url?: undefined };

export type AskStatus = "asking" | "answered" | "failed" | "interrupted" | "stopped";

/** An ask's status, an older Whooper's saved ask counting as answered. */
export const askStatus = (ask: Ask): AskStatus => ask.status ?? "answered";

export type Verdict = "approve_once_ci_passes" | "look_first";

/** A finding in findings.json (schemas/findings.json), with the fields the page and its fake host read. */
export interface Finding {
  id: string;
  path: string;
  line: number;
  side: "LEFT" | "RIGHT";
  /** Whether the line is inside a hunk of the PR's diff, where GitHub takes an inline comment, which
   * whooper-show adds from diff.patch; whooper-submit refuses a review that includes a comment
   * elsewhere (exit 14), and a safe run's first drafts leave such a comment out. */
  in_diff: boolean;
  title: string;
  draft: string;
  /** comment for a comment the user added (Drafts' comments), and dropped for a candidate the review
   * left out (FindingsResult's dropped), which findings.json's findings never hold. */
  kind: "caller_visible_bug" | "ci_failure" | "nit" | "question" | "evidence" | "other" | "comment" | "dropped";
}

/** A candidate comment the review considered and left out, from findings.json's dropped as
 * whooper-show keeps it: the page shows it as a draft comment that starts left out, with why. */
export interface DroppedComment {
  /** d1, d2, and so on. */
  id: string;
  path: string;
  /** Absent when the point is about no line of the diff. */
  line?: number;
  side: "LEFT" | "RIGHT";
  /** Whether the line is inside a hunk of the PR's diff, which whooper-show adds; false without a line. */
  in_diff: boolean;
  title: string;
  /** The comment as it would post, opened with its Conventional Comments label. */
  body: string;
  /** Why the review left it out, in plain words. */
  reason: string;
}

/** A reply a follow-up drafted in the thread of a comment the user posted whose fix or answer doesn't
 * hold, from findings.json's thread_replies as whooper-show keeps it, or the retraction Whooper drafts
 * of a comment that was wrong itself: whooper-submit posts it as a reply in that thread on GitHub, and
 * resolves the thread after a retraction. */
export interface ThreadReply {
  /** reply-r1-c2 for the reply to r1-c2, reply-r2-m for the reply to round 2's review message (reply-c1
   * and reply-m from before rounds), retract-r1-c2 for the retraction of r1-c2. */
  id: string;
  /** retraction for a retraction, which posts as written, counts for nothing against approving, and
   * resolves its thread; thread_reply, or absent from an older Whooper, for any other. */
  kind?: "thread_reply" | "retraction";
  /** The item it answers, by its ID in follow-up.json, such as r1-c2, or r2-m for a review message. */
  comment: string;
  /** That comment's GitHub ID and link; null for a review message, which has no thread. */
  github_id: number | null;
  url: string | null;
  /** null for a review message, whose reply posts as a comment in the PR's conversation. */
  path: string | null;
  line: number | null;
  title: string;
  /** The reply as it would post, opened with its Conventional Comments label. */
  body: string;
  /** For a review message, the message the reply quotes above its body when it posts. */
  quote?: string;
}

/** findings.json, which fits schemas/findings.json. */
export interface FindingsResult {
  status: "reviewed" | "skipped";
  skip_reason: string;
  approval: { verdict: Verdict; reason: string };
  findings: Finding[];
  /** The candidates the review left out that Whooper keeps; absent for a review from before Whooper
   * read them. */
  dropped?: DroppedComment[];
  /** A follow-up's replies in the threads of the user's comments that Whooper keeps; absent for any
   * other review. */
  thread_replies?: ThreadReply[];
}

/** What `bin/whooper-draft <run_id>` prints: the review's event and message, and per finding ID
 * whether its comment is included and, once edited, its text. */
export interface Drafts {
  event: "APPROVE" | "COMMENT";
  message: string;
  /** Per finding or added comment ID. */
  findings: Record<string, { included: boolean; text?: string; fix_included?: boolean }>;
  /** The comments added on lines of the diff, `whooper draft add`, as you-1, you-2, and so on, in
   * the order added; absent before the first. */
  comments?: AddedComment[];
  /** The IDs of the places to look whose suggested comment the user dismissed, `whooper draft
   * dismiss`; absent before the first. */
  dismissed?: string[];
  /** The IDs of the candidates the review left out, and of a follow-up's thread replies, that the user
   * discarded, `whooper draft remove`, which the page no longer shows and which never post; absent
   * before the first. */
  discarded?: string[];
}

/** A comment added on a line of the diff, from a selection or an answer, or carried in from the PR's
 * previous review (src/carried.rs). */
export interface AddedComment {
  id: string;
  path: string;
  /** null only for a carried comment whose line is gone. */
  line: number | null;
  side: "LEFT" | "RIGHT";
  text: string;
  /** Who wrote it: the user, the review's agent in its answer to ask `ask`, or the review's agent as
   * the suggested comment of place to look `place`; submit marks the agent's "AI comment (vetted)".
   * Absent, from before comments had an origin, it is the user's. `finding` is a carried comment that
   * was a finding or left-out candidate of the previous review, which posts as that finding would. */
  origin?: "user" | "ask" | "place" | "finding";
  ask?: number;
  /** For origin ask: the Ask conversation on eevee-chat whose answer it is (whooper draft --from-chat). */
  chat?: string;
  place?: string;
  /** For origin finding: the finding's kind, which labels a text without a label, and its title. */
  kind?: Finding["kind"];
  title?: string;
  /** Where a carried comment came from, and how this review placed it. */
  carried?: Carried;
}

/** Where a draft carried in from the PR's previous review came from: that review's run and draft ID;
 * whether it still applies, may need a look (check_nearby), is fixed, or doesn't hold, as the review
 * said, or when it said nothing, unchecked or line_gone as Whooper moved it by line (a review from
 * before unchecked says still_applies by line); the quiet note the card shows, such as "Check this
 * still applies: lines 40–48 changed"; for one Whooper starts left out, why; and the head the draft
 * was first written at, which the next review's agent compares against (none for a draft carried
 * before Whooper saved it). */
export interface Carried {
  run_id: string;
  id: string;
  status: "still_applies" | "check_nearby" | "fixed" | "doesnt_hold" | "unchecked" | "line_gone";
  how: "review" | "line";
  note?: string;
  reason?: string;
  written_at?: string;
}

/** Lines inside one hunk of a file of diff.patch, counted in the head, or for a deleted file at the
 * merge base. */
export interface LineRange {
  path: string;
  start_line: number;
  end_line: number;
}

/** One part of overview.json that Whooper left out, trimmed, or split because it broke a rule, or a
 * file it found no layer for. `reason` follows "Whooper <action> 1 <item>: ", as in "Whooper trimmed
 * 1 place: its lines 82–98 span 2 changes in the diff (60–88 and 92–98), so the walkthrough shows
 * 82–88". */
export interface OverviewProblem {
  action: string;
  /** Such as place, suggested comment, layer, layer range, or file. */
  item: string;
  /** Where the run wrote it, such as places[3]. */
  at: string;
  /** The part's title, its layer's for a layer range, its place's for a suggested comment, or a file's path. */
  title: string | null;
  reason: string;
}

/** The overview a review wrote in overview.json (schemas/overview.json), as Whooper keeps it: without
 * the parts that broke a rule checked against diff.patch, which overview_problems lists. */
export interface Overview {
  /** An older review's summary, which About this PR shows as its point, or as How it works for a
   * review with an explainer; reviews no longer write it. */
  summary?: string;
  verdict_reason: string;
  /** An older review's rows of what each caller saw before and after, under What it does; reviews
   * no longer write them. */
  before_after?: { label: string; before: string; after: string }[];
  /** At most 5, most important first. */
  places: (LineRange & {
    id: string;
    title: string;
    /** What the PR changes here, before and after; what could go wrong, with one example; and what
     * to look at and how to tell whether it's right. A review from before them has `reason` instead. */
    does?: string;
    risk?: string;
    check?: string;
    /** An older review's one sentence on what to check and why. */
    reason?: string;
    evidence: { kind: "ran" | "read" | "searched"; detail: string };
    /** What this part of the system is and who uses it, in one sentence, before `does`; or an older
     * review's short line on what the code does, above its reason. Nothing shows when it is absent. */
    context?: string;
    /** A comment the review's agent suggests the user post about these lines, on `line` or else the
     * place's last line, which Places to look offers to add as a draft. */
    suggested_comment?: { body: string; line?: number };
  })[];
  /** The change in reading order: each file diff.patch shows lines of is in at least one layer, and may be in several. */
  layers: { id: string; title: string; intent: string; read_hint: "read" | "skim" | "skip"; ranges: LineRange[] }[];
  flow: {
    title: string;
    input: string;
    calls: {
      from: string;
      to: string;
      label: string;
      status: "same" | "added" | "removed" | "changed";
      old_label: string | null;
      path: string | null;
      line: number | null;
    }[];
  } | null;
  checked: string[];
  /** What the run could not check: each a gap with the step that would check it, or a review's one
   * line from before `how`. */
  not_checked: (string | { gap: string; how: string })[];
  /** An older review's Before this PR … Now …, which About this PR shows where the explainer lacks
   * its own, and the code that makes the change, shown with How it works; all three or none, or the
   * two without code_line. */
  before?: string;
  now?: string;
  code_line?: string;
  /** How hard the PR is to undo once merged, and why. */
  undo?: { level: "easy" | "moderate" | "hard"; reason: string };
  /** What the PR can break if it is wrong, in one short line. */
  can_break?: string;
  /** For a PR in a stack, a short label for PRs of `stack`, and when every label has one, the area
   * each changes, at most 3 areas, which the stack map draws as columns. */
  stack_labels?: { pr: number; label: string; area?: string }[];
  /** About this PR, in plain words for a reader new to the codebase, which the walkthrough opens
   * with: the point, why, what changes, how, the design decisions, where it fits, and the terms it
   * uses. A review from before it has none, and one from before its point has only what, why,
   * how_it_fits, and glossary, until whooper explain writes one. */
  explainer?: Explainer;
  /** For a follow-up review, what became of each comment and review message the user posted that it
   * checked, by its ID in follow-up.json; a settled item has no entry. */
  follow_up?: {
    summary: string;
    /** problem says what is still wrong, for fixed_incorrectly and answer_wrong. */
    comments: { id: string; summary: string; status: FollowUpStatus; evidence: string; problem?: string; path?: string | null; line?: number | null }[];
  };
}

/** stack.json: the PR's stack as Whooper last read it from GitHub, bottom first: the PRs below the
 * PR, the PR, and the PRs built on it. */
export interface SavedStack {
  prs: { pr: number; title: string; state: "open" | "merged" | "closed"; draft: boolean; base_ref: string; head_ref: string }[];
  /** The read stopped at 40 PRs, so the stack may have more. */
  cut: boolean;
  fetched_at: string;
}

/** A commit of the PR after the one the review read, from the repo's clone. */
/** One kind of part of a review, as since_impact counts it: every part's ID, and those of the parts
 * on lines the commits since the review change. */
export interface SinceParts {
  ids: string[];
  changed: string[];
}

/** whooper show's since_impact, from since.json, which whooper sync and the page's check of one PR
 * (sync --run) save once they fetch the PR's new head: which of the overview's places (by their
 * lines), its layers (by their files), and the draft comments on a line (findings, the left-out
 * candidates not discarded, and added comments) sit where the author's commits since the review
 * change code. Only the author's own change counts: base says the reviewed change was replayed onto a
 * moved base (replayed) or the base did not move (same_base), or that the replay conflicted, so the
 * counts may include the base branch's changes (base_changes), or that it kept the reviewed side where
 * the base edited the same lines (resolved), so in resolved's files they may include the base's edits.
 * files is how many files the commits change; at is when Whooper worked it out. */
export interface SinceImpact {
  reviewed_head: string;
  head: string;
  base: "same_base" | "replayed" | "resolved" | "base_changes";
  /** For base resolved: the files where the base and the reviewed change edited the same lines, and
   * the merge bases the base moved between. Null otherwise; an older Whooper leaves it out. */
  resolved?: { files: string[]; old_base: string; new_base: string } | null;
  at: string;
  files: number;
  places: SinceParts;
  layers: SinceParts;
  drafts: SinceParts;
}

/** What `whooper sync --run <run-id>` prints: whether it read the PR's head now (checked), why not,
 * and the PR's entry it saved in sync/last.json. */
export interface HeadCheck {
  run_id: string;
  checked: boolean;
  why: string | null;
  entry: Record<string, unknown> | null;
}

export interface CommitSinceReview {
  sha: string;
  title: string;
  author: string;
  at: string;
  files: string[];
}

/** A file outside the PR that changed together with partner, one of the PR's files: in `commits` of
 * partner's commits in the 90 days before the review, `ratio` of them. */
export interface CoChange {
  path: string;
  partner: string;
  ratio: number;
  commits: number;
}

/** How the code a review's diff changes connects (connections.json): the declarations the diff adds,
 * changes, or removes, the code that calls or uses them, one level up, and how each link was found. */
export interface Connections {
  nodes: {
    /** <path>:<name>, which edges name. */
    id: string;
    /** As the language names it, such as Total, (*Cart).Total for a Go method, or Cart.total in Python. */
    name: string;
    kind: "func" | "method" | "type" | "var" | "const";
    /** In the head, or for removed code at the merge base. */
    path: string;
    line: number;
    /** unchanged for code the diff leaves alone, which calls or uses changed code. */
    change: "added" | "changed" | "removed" | "unchanged";
    lines_changed: number;
  }[];
  /** From the code that calls or uses a node to that node. */
  edges: { from: string; to: string; kind: "calls" | "uses"; found_by: "gopls" | "typescript" | "name_search" }[];
  /** What the graph can miss, in plain words, such as that it keeps at most 40 nodes. */
  limits: string[];
}

/** Which of the lines a review's diff adds to Go, JavaScript, and TypeScript code no test ran (test_gaps.json),
 * from go test with coverage of the changed packages and one Vitest or Jest run with coverage in each changed
 * package.json's folder, run before the review run started. */
export interface TestGaps {
  /** false when Whooper could measure nothing, such as when the head does not build; reason then says why. */
  measured: boolean;
  reason: string | null;
  /** The commands Whooper ran, joined by "; ", each that runs in another folder as (cd <folder> && <command>). */
  tool: string;
  /** Each changed line no test ran, in the head, and each changed Go line tests ran that Whooper changed with
   * gremlins: survived when every test of its package still passed, caught when one failed, with change saying what
   * changed, such as "`>` to `>=`". At most 7 survived or caught lines a file; gremlins names no test. */
  lines: { path: string; line: number; status: "not_run" | "survived" | "caught"; change?: string }[];
  /** The changed lines that hold statements, and how many of them a test ran; all 0 when nothing was measured.
   * survived and caught count those lines, once the mutation step ran. */
  summary: { changed_lines: number; run: number; not_run: number; survived?: number; caught?: number };
  /** What the measure can miss, in plain words, such as that a test can run a line without checking it. */
  limits: string[];
}

/** What the Go functions a review run chose return for the inputs it chose (examples.json), from the test it
 * wrote, which Whooper ran once at the head and twice at the merge base. Only what the test printed fills a row. */
export interface Examples {
  /** In the head. */
  functions: { name: string; path: string; line: number }[];
  rows: {
    function: string;
    input: string;
    /** What the test printed at the merge base and at the head, or null. */
    before: string | null;
    after: string | null;
    /** flaky when the two runs at the merge base printed different results, error when a run printed none. */
    status: "same" | "different" | "flaky" | "error";
    /** ran_head_only for a function the PR adds. */
    label: "ran_base_and_head" | "ran_head_only" | "not_compared";
    /** Why the row is not compared or is new, or null. */
    note: string | null;
  }[];
  /** What the table can miss, in plain words. */
  limits: string[];
}

/** A review that finished with findings, as the page draws it, from what whooper-show prints. */
export interface Review {
  run_id: string;
  /** <owner>/<repo> */
  repo: string;
  pr: number;
  /** github.json's PR title and author; null when the review's GitHub fetch failed. */
  title: string | null;
  author: string | null;
  findings: FindingsResult;
  drafts: Drafts;
  /** diff.patch: the PR's change, git diff <merge base> HEAD. */
  patch: string;
  /** The overview is null when the review wrote none or Whooper dropped all of it, and the commits
   * since are null when Whooper cannot tell. */
  overview: Overview | null;
  /** Each part of the overview Whooper left out or trimmed, which the walkthrough lists. */
  overview_problems: OverviewProblem[];
  /** Why Whooper dropped the whole overview, which the Diff says; null when it didn't. */
  overview_dropped: string | null;
  /** Each candidate the review left out that Whooper skipped, as it broke the schema, and why. */
  dropped_problems: OverviewProblem[];
  commits_since_review: CommitSinceReview[] | null;
  since_impact: SinceImpact | null;
  /** At most 5, highest ratio first. */
  co_change: CoChange[];
  /** null when the review saved no connections.json. */
  connections: Connections | null;
  /** null when the PR changes no Go code or the review saved no test_gaps.json. */
  test_gaps: TestGaps | null;
  /** null when the review run chose no examples. */
  examples: Examples | null;
  /** The agents' captures of what the change does, oldest first (Shown's captures). */
  captures: Capture[];
  /** The fixes made for the review's comments (Shown's fixes). */
  fixes: Fixes;
  /** places.patch, which shows each place's lines with 3 lines around them; null for a review from
   * before whooper-review saved it, whose places show from `patch`. */
  places_patch: string | null;
  /** The rewrite of the places in plain words, while it runs and after; null when never asked for. */
  places_rewrite: PlacesRewrite | null;
  /** The writing of About this PR, while it runs and after; null when never asked for. */
  explain: ExplainRecord | null;
  /** The explanations of changed functions the page asked for, oldest first. */
  code_explains: CodeExplainRecord[];
  /** The review's head commit, run.json's head_sha; null when it has none. */
  head_sha: string | null;
  /** The AI that ran the review, run.json's agent, such as codex; null or left out when it has none. */
  agent?: string | null;
  /** run.json's scope, what the review read; null or left out when it has none. */
  scope?: ReviewScope | null;
  /** What run.json's base_change says, such as "Base changed since queued: #4510 merged, now based on
   * master", when the PR's base changed on GitHub after the review was queued; null or left out else. */
  base_change?: string | null;
  /** What run.json's environment_generated says, when the review wrote its repo's environment file;
   * null or left out else. */
  environment_generated?: string | null;
  /** How the review's sessions merged, and the session whose overview, examples, and places the
   * review shows now, which the session switch picks; null or left out for one session. */
  sessions?: SessionsRecord | null;
  session?: number;
}

/** An overview's explainer: `point` or `what` always, and each other part that kept its rules.
 * before and now come together or not at all. */
export interface Explainer {
  point?: string;
  why?: string;
  what?: string;
  before?: string;
  now?: string;
  how?: string;
  /** The key functions or files `how` names, each where it starts in the reviewed head. */
  code?: { name: string; path: string; line: number }[];
  /** The choices the PR made, each with the option it passed over and the tradeoff; inferred when
   * the PR doesn't say why; path and line where the choice shows, when one place does. */
  decisions?: { choice: string; alternative: string; tradeoff: string; inferred?: boolean; path?: string; line?: number }[];
  how_it_fits?: string;
  glossary?: { term: string; definition: string }[];
}

/** explain.json, as whooper show reads it: whooper explain's writing of a review's About this PR.
 * queued while a batch waits to start it, explaining with the steps its agent took so far (Claude's
 * and Codex's only), then explained with each part Whooper left out and why and the line it printed;
 * failed with why; stopped by the user; or interrupted when its process went away. */
export interface ExplainRecord {
  status: "queued" | "explaining" | "explained" | "failed" | "stopped" | "interrupted";
  agent?: string;
  started_at?: string;
  ended_at?: string;
  steps?: string[];
  problems?: OverviewProblem[];
  line?: string;
  error?: string;
}

/** One code-explain/<key>.json, as whooper show reads it: whooper explain-code's explanation of one
 * changed function, or hunk, `name` in `path`, at the review's head. explaining with the steps its
 * agent took so far (Claude's and Codex's only), then explained with the explanation and each part
 * Whooper left out and why; failed with why; stopped by the user; or interrupted when its process
 * went away. */
export interface CodeExplainRecord {
  status: "explaining" | "explained" | "failed" | "stopped" | "interrupted";
  path: string;
  name: string;
  /** The lines it was asked about, first and last, in the head. */
  lines: [number, number];
  head: string;
  agent?: string;
  started_at?: string;
  ended_at?: string;
  steps?: string[];
  explanation?: CodeExplanation;
  problems?: string[];
  error?: string;
}

/** What whooper explain-code saves: what the code does, what the PR changed in it, its callers with
 * the change's effect on each, and questions to ask next. */
export interface CodeExplanation {
  does: string;
  changed?: string;
  callers: { path: string; line: number; name: string; effect: string }[];
  questions: string[];
}

/** places-rewrite.json, as whooper show reads it: whooper rewrite-places's rewrite of a review's
 * places to look in plain words. queued while a batch waits to start it, rewriting with the steps
 * its agent took so far (Claude's only), then rewritten with how many places it rewrote, each place it
 * kept the old words of and why, and the line it printed; failed with why; stopped by the user; or
 * interrupted when its process went away. */
export interface PlacesRewrite {
  status: "queued" | "rewriting" | "rewritten" | "failed" | "stopped" | "interrupted";
  agent?: string;
  started_at?: string;
  ended_at?: string;
  steps?: string[];
  rewritten?: number;
  problems?: { id: string; title: string | null; reason: string }[];
  line?: string;
  error?: string;
}

/** One whooper-draft change: include <id>, leave-out <id>, text <id> <text>, add <path> <side> <line>
 * <text> [--from-ask <ask>], remove <id>, approve, comment, or message <text>. */
export type DraftChange =
  | { op: "include" | "leave-out" | "include-fix" | "leave-out-fix"; finding: string }
  | { op: "text"; finding: string; text: string }
  | { op: "add"; path: string; side: "LEFT" | "RIGHT"; line: number; text: string; fromAsk?: number; fromChat?: string; fromPlace?: string }
  | { op: "remove"; finding: string }
  | { op: "dismiss"; place: string }
  | { op: "approve" | "comment" }
  | { op: "message"; text: string };

export type PageMessage =
  | { version: typeof PROTOCOL_VERSION; type: "ready" }
  | { version: typeof PROTOCOL_VERSION; type: "call"; id: number; action: string; args: string[] }
  | { version: typeof PROTOCOL_VERSION; type: "open_url"; id: number; url: string }
  | { version: typeof PROTOCOL_VERSION; type: "open_file"; id: number; path: string }
  | { version: typeof PROTOCOL_VERSION; type: "start"; id: number };

/** How far a failed call got, and when Whooper's command refused, its exit code and stderr. */
export type ActionFailure = { stage?: "cancelled" | "preview" | "run"; exit_code?: number | null; stderr?: string };

/** A failed call as the page's promises reject with it: the host's message, and what else it said. */
export class CallError extends Error {
  constructor(
    message: string,
    readonly failure: ActionFailure = {},
  ) {
    super(message);
  }
}

export type HostUpdate =
  | { type: "result"; reply_to: number; json: unknown }
  | ({ type: "error"; reply_to?: number; message: string } & ActionFailure)
  | { type: "open"; route: string }
  | { type: "changed"; files: string[] | null }
  | { type: "theme"; mode: "light" | "dark" };

export type HostMessage = HostUpdate & { version: typeof PROTOCOL_VERSION };

const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

/** Whether message has exactly the keys required, plus any of optional. */
function hasKeys(message: Record<string, unknown>, required: string[], optional: string[] = []): boolean {
  const keys = Object.keys(message);
  return required.every((key) => keys.includes(key)) && keys.every((key) => required.includes(key) || optional.includes(key));
}

/** The host message in data, or null when data is not one: another version, an unknown type, or a
 * field missing, extra, or of the wrong kind. */
export function readHostMessage(data: unknown): HostMessage | null {
  if (!isRecord(data) || data.version !== PROTOCOL_VERSION) return null;
  switch (data.type) {
    case "result":
      return hasKeys(data, ["version", "type", "reply_to", "json"]) && Number.isSafeInteger(data.reply_to) ? (data as HostMessage) : null;
    case "error":
      return hasKeys(data, ["version", "type", "message"], ["reply_to", "stage", "exit_code", "stderr"]) &&
        typeof data.message === "string" &&
        (data.reply_to === undefined || Number.isSafeInteger(data.reply_to)) &&
        (data.stage === undefined || data.stage === "cancelled" || data.stage === "preview" || data.stage === "run") &&
        (data.exit_code === undefined || data.exit_code === null || Number.isSafeInteger(data.exit_code)) &&
        (data.stderr === undefined || typeof data.stderr === "string")
        ? (data as HostMessage)
        : null;
    case "open":
      return hasKeys(data, ["version", "type", "route"]) && typeof data.route === "string" && data.route.startsWith("/")
        ? (data as HostMessage)
        : null;
    case "changed":
      return hasKeys(data, ["version", "type", "files"]) &&
        (data.files === null || (Array.isArray(data.files) && data.files.every((file) => typeof file === "string")))
        ? (data as HostMessage)
        : null;
    case "theme":
      return hasKeys(data, ["version", "type", "mode"]) && (data.mode === "light" || data.mode === "dark") ? (data as HostMessage) : null;
    default:
      return null;
  }
}

/** The most arguments one call passes, and the most characters they hold together, as Prompting Time
 * limits a page's call; the page splits a call on many reviews into calls within them. */
export const MAX_CALL_ARGS = 64;
export const MAX_CALL_ARGS_LENGTH = 64 * 1024;
/** The most of a page's calls Prompting Time runs at once. Before c64fd8c a call past it got an error
 * at once; since then it waits its turn, up to 64 more. The fake host still refuses it, so a test
 * catches a page that piles up calls; the page runs at most READS_AT_ONCE reads at once. */
export const MAX_CALLS_IN_FLIGHT = 16;

/** Why Prompting Time runs no call with args, naming the limit they pass, or null when they fit, in
 * Prompting Time's words; the fake host answers such a call with it. Prompting Time before 8162643
 * dropped such a call with no reply, so the page never sends one. */
export function callArgsRefusal(args: readonly string[]): string | null {
  if (args.length > MAX_CALL_ARGS)
    return `Prompting Time passes at most ${MAX_CALL_ARGS} arguments to one call, and this call has ${args.length}; nothing ran. Split it into calls of ${MAX_CALL_ARGS} or fewer.`;
  const length = args.reduce((total, arg) => total + arg.length, 0);
  if (length > MAX_CALL_ARGS_LENGTH)
    return `Prompting Time passes at most ${MAX_CALL_ARGS_LENGTH} characters of arguments to one call, and this call's arguments hold ${length}; nothing ran.`;
  return null;
}

/** The page message in data, or null when data is not one: the check Prompting Time runs on what the
 * page sends before it runs anything, which the fake host runs too. A call past the argument limits
 * fits; Prompting Time then refuses it with callArgsRefusal's words. */
export function readPageMessage(data: unknown): PageMessage | null {
  if (!isRecord(data) || data.version !== PROTOCOL_VERSION) return null;
  if (data.type === "ready") return hasKeys(data, ["version", "type"]) ? (data as PageMessage) : null;
  if (data.type === "open_url")
    return hasKeys(data, ["version", "type", "id", "url"]) && Number.isSafeInteger(data.id) && typeof data.url === "string" ? (data as PageMessage) : null;
  if (data.type === "open_file")
    return hasKeys(data, ["version", "type", "id", "path"]) && Number.isSafeInteger(data.id) && typeof data.path === "string" ? (data as PageMessage) : null;
  if (data.type === "start") return hasKeys(data, ["version", "type", "id"]) && Number.isSafeInteger(data.id) ? (data as PageMessage) : null;
  if (data.type !== "call" || !hasKeys(data, ["version", "type", "id", "action", "args"])) return null;
  const fits =
    Number.isSafeInteger(data.id) &&
    typeof data.action === "string" &&
    data.action !== "" &&
    Array.isArray(data.args) &&
    data.args.every((arg) => typeof arg === "string");
  return fits ? (data as PageMessage) : null;
}
