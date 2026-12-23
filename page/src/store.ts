import { createSignal, createStore, snapshot } from "solid-js";
import { withSession } from "./sessions";
import { applyTheme } from "solid-ditto";
import {
  askStatus,
  CallError,
  fixIncluded,
  MAX_CALL_ARGS,
  PROTOCOL_VERSION,
  readHostMessage,
  type AddedComment,
  type Ask,
  type AskChat,
  type BatchResults,
  type SwarmStarted,
  type CaptureSide,
  type CaptureStarted,
  type FixesStarted,
  type Drafts,
  type DroppedComment,
  type FileLines,
  type HeadCheck,
  type PostedMessage,
  type Processes,
  type ReviewDecision,
  type DraftChange,
  type Finding,
  type QueuedReview,
  type Review,
  type RequestResult,
  type SavedImage,
  type ReviewList,
  type Shown,
  type StatusReview,
  type RoundStep,
  type ThreadReply,
  type WhooperStatus,
} from "./protocol";
import type { Line } from "./feedback";
import { keepSame } from "./same";
import { commentLabel, TITLE } from "./text";

/** How the page reaches its host: in Prompting Time, the parent window; in tests, the fake host. */
export interface HostLink {
  post(message: unknown): void;
  /** Calls receive with each message the host sends, until the returned function is called. */
  listen(receive: (data: unknown) => void): () => void;
}

/** The parent window. Only messages from it count, and the page posts only to it. The page's
 * sandbox gives it an opaque origin and no say over its parent, so it posts to any origin. */
export function parentLink(): HostLink {
  return {
    post: (message) => window.parent.postMessage(message, "*"),
    listen: (receive) => {
      const onMessage = (event: MessageEvent) => {
        if (event.source === window.parent) receive(event.data);
      };
      window.addEventListener("message", onMessage);
      return () => window.removeEventListener("message", onMessage);
    },
  };
}

/** What a route shows: the list of reviews, the past reviews, the causes that stop every review, the
 * processes, the settings, one review, or one cause. */
export type Place =
  | { kind: "home" }
  | { kind: "past" }
  | { kind: "causes" }
  | { kind: "processes" }
  | { kind: "settings" }
  | { kind: "review"; runId: string }
  | { kind: "cause"; cause: string }
  | null;

/** The place a route names: / for the reviews, which Prompting Time opens from Whooper's name, /past,
 * /causes, /processes, and /settings for the page's other tabs, and the routes of whooper-status's
 * items and blockers; null for any other route. /cleanups, the Processes tab's route before it
 * replaced the Cleanups tab, opens the processes. */
export function placeOf(route: string | null): Place {
  if (route === "/") return { kind: "home" };
  if (route === "/past") return { kind: "past" };
  if (route === "/causes") return { kind: "causes" };
  if (route === "/processes" || route === "/cleanups") return { kind: "processes" };
  if (route === "/settings") return { kind: "settings" };
  const match = route ? /^\/(reviews|causes)\/([^/]+)$/.exec(route) : null;
  if (!match) return null;
  const id = decodeURIComponent(match[2]);
  return match[1] === "reviews" ? { kind: "review", runId: id } : { kind: "cause", cause: id };
}

/** How far back the Reviews and Past reviews tabs list reviews: today, the last 7 or 30 days, or all of them. */
export type Span = "today" | "week" | "month" | "all";

/** The days each span covers, today among them; all time has none. */
const SPAN_DAYS: Record<Span, number | null> = { today: 1, week: 7, month: 30, all: null };

/** The start of span's first day at midnight here, as whooper-reviews' --since takes it, or null for all time. */
export function sinceOf(span: Span, now = new Date()): string | null {
  const days = SPAN_DAYS[span];
  return days === null ? null : new Date(now.getFullYear(), now.getMonth(), now.getDate() - (days - 1)).toISOString();
}

export interface PageState {
  /** The route Prompting Time opened, or the page moved to since, or null until it opens one. */
  route: string | null;
  /** What whooper-status printed last, or null before the first read. */
  status: WhooperStatus | null;
  /** What whooper processes printed last, which the Processes tab reads while it shows, or null
   * before its first read. */
  processes: Processes | null;
  /** How far back the lists go; today until the user picks another span. */
  span: Span;
  /** What whooper-reviews printed for the span, or null while it is read. */
  listed: ReviewList | null;
  /** What whooper-show printed for the open review, or null while it is read. */
  shown: Shown | null;
  /** The open review, when it finished with findings, which the diff draws. */
  review: Review | null;
  /** For a review with several sessions, the session whose overview the user switched to, by run;
   * a review left out shows the session sessions.json names. */
  sessions: Record<string, number>;
  /** Why the last read failed, or null. */
  loadError: string | null;
  /** The Ask panel's answers this session, which whooper-show lists too once it reads the review again. */
  asked: Ask[];
  /** Each review's Ask queues, by run and then by the number of the ask that started the
   * conversation, from asks/queue.json as the page first read the review and the page's own since. */
  askQueues: Record<string, Record<string, AskQueue>>;
  /** What the last draft comment the Comment box saved or the last Discard did, "Added a draft comment
   * on …" or "Discarded. …", which the Submit bar and the decision bar show once the box or the card is
   * gone; null before one. */
  draftsSaid: string | null;
  /** The runs whose submit the user confirmed and whooper-submit still posts, whose rows say
   * "Sending…". */
  sending: string[];
  /** The last submit that failed after the user confirmed it and the page went back to the list:
   * its run, why, and the flags it ran with, which its decision bars show and keep when the review
   * opens again; null once the user submits again. */
  submitFailure: { run_id: string; message: string; flags: string[] } | null;
  /** The lists' word on the last submit, which returned to the list: "Posting approval for
   * example-org/widgets#4187…" or "Posting review for …" while it posts, then "Approved
   * example-org/widgets#4187." or "Posted review for …", or why it failed; null before one, and
   * once the user opens a review after it ended. */
  notice: Line | null;
}

export type PageStore = ReturnType<typeof createPageStore>;

/** What whooper ask --json prints when it starts an Ask conversation on eevee-chat, as it does for
 * every conversation the user starts: the chat's id (the state it prints too goes unread; the
 * review's asks are read again). */
export interface StartedChat {
  chat: string;
}

/** What AgentChat calls for one Ask conversation (store.chat), each a promise that rejects with why
 * Whooper refused. */
export interface AskChatActions {
  send(text: string): Promise<void>;
  steer(message: { text: string } | { queued: string }): Promise<void>;
  stop(): Promise<void>;
  queueEdit(id: string, text: string): Promise<void>;
  queueRemove(id: string): Promise<void>;
  queueResume(): Promise<void>;
  answer(request: string, reply: { option: string; guidance?: string } | { answers: string[] }): Promise<void>;
}

/** A follow-up the user queued in the Ask panel: its question, and a number the page gives it for
 * Edit and Remove. */
export interface QueuedAsk {
  id: number;
  question: string;
}

/** One conversation's queue: the follow-ups the user sent while an answer ran, which the page asks
 * one at a time, in order, as each answer ends. */
export interface AskQueue {
  /** The follow-ups waiting, oldest first, which whooper ask --queue saves in asks/queue.json. */
  queued: QueuedAsk[];
  /** The follow-up whose whooper ask call runs, with the newest ask's number in the run when it
   * started, until the call ends. */
  sending: { question: string; after: number } | null;
  /** Why whooper ask refused the last follow-up before it started it; the queue waits for Resume. */
  refused: string | null;
  /** The conversation's newest ask as the page read it when its last call ended: a read of the asks
   * that started before then shows less, and sends nothing. */
  seen: number;
  /** Why the last save of the queue failed, or null. */
  saveFailed: string | null;
}

/** What one call of an action printed for run `id`, or the host's error message when it failed. */
export type Outcome = { id: string; printed: string; error?: undefined } | { id: string; printed?: undefined; error: string };

/** The review whose findings the diff draws, from what whooper-show printed, or null for a review that
 * runs, waits, or failed, which has none; for a review with several sessions, with the overview of
 * session, when the user switched to one (withSession). */
function reviewOf(shown: Shown, session?: number): Review | null {
  const review = mergedReview(shown);
  return review && withSession(review, shown, session);
}

function mergedReview(shown: Shown): Review | null {
  if (shown.outcome !== "reviewed" || !shown.findings || !shown.drafts || !shown.run) return null;
  return {
    run_id: shown.run_id,
    repo: shown.run.repo,
    // Local work has no PR; 0 names none, as Description reads it.
    pr: shown.run.pr ?? 0,
    title: shown.title,
    author: shown.author,
    findings: shown.findings,
    drafts: shown.drafts,
    patch: shown.diff ?? "",
    overview: shown.overview,
    overview_problems: shown.overview_problems ?? [],
    overview_dropped: shown.overview_dropped ?? null,
    dropped_problems: shown.dropped_problems ?? [],
    commits_since_review: shown.commits_since_review,
    since_impact: shown.since_impact ?? null,
    co_change: shown.co_change,
    connections: shown.connections,
    test_gaps: shown.test_gaps,
    examples: shown.examples,
    captures: shown.captures ?? [],
    fixes: shown.fixes ?? { jobs: [], comments: {} },
    places_patch: shown.places_patch ?? null,
    places_rewrite: shown.places_rewrite ?? null,
    explain: shown.explain ?? null,
    code_explains: shown.code_explains ?? [],
    head_sha: shown.run.head_sha ?? null,
    agent: shown.run.agent ?? null,
    scope: shown.run.scope ?? null,
    base_change: shown.run.base_change?.note ?? null,
    environment_generated: shown.run.environment_generated?.note ?? null,
  };
}

/** The candidates the review left out that the user hasn't discarded, in findings.json's order. */
export function droppedComments(review: Review): DroppedComment[] {
  const discarded = review.drafts.discarded ?? [];
  return (review.findings.dropped ?? []).filter((d) => !discarded.includes(d.id));
}

/** Whether id, an item of follow-up.json, is a review message: m from before rounds, r1-m, r2-m, ... since. */
export const isMessage = (id: string) => id === "m" || id.endsWith("-m");

/** How the page names item id: "your comment c1" and "your review message" from before rounds, "your
 * round 1 comment c2" and "your round 2 review message" since, as whooper-submit does. */
export function itemName(id: string): string {
  const match = /^r(\d+)-(.+)$/.exec(id);
  const [round, rest] = match ? [match[1], match[2]] : [null, id];
  if (rest === "m") return round ? `your round ${round} review message` : "your review message";
  return round ? `your round ${round} comment ${rest}` : `your comment ${rest}`;
}

/** A follow-up's replies in the threads of the user's comments that the user hasn't discarded, in
 * findings.json's order; none for any other review. */
export function threadReplies(review: Review): ThreadReply[] {
  const discarded = review.drafts.discarded ?? [];
  return (review.findings.thread_replies ?? []).filter((r) => !discarded.includes(r.id));
}

/** The IDs of the candidates the review left out, and of the drafts carried in from the PR's previous
 * review that Whooper started left out, that the user hasn't included or left out since: the drafts
 * don't name them. The page counts these as "left out by Whooper", apart from the user's. */
export function leftOutByWhooper(review: Review): string[] {
  return [...droppedComments(review), ...(review.drafts.comments ?? []).filter((c) => c.carried)]
    .filter((d) => review.drafts.findings[d.id] === undefined)
    .map((d) => d.id);
}

/** Why Whooper started draft `id` left out, while the user hasn't included or left it out: the
 * review's reason for a candidate it left out, or for a carried draft, the review's "Fixed in …" or
 * "line gone — check placement". Undefined for any other draft. */
export function whyLeftOut(review: Review, id: string): string | undefined {
  if (review.drafts.findings[id] !== undefined) return undefined;
  return droppedComment(review, id)?.reason ?? addedComment(review, id)?.carried?.reason;
}

/** The candidate the review left out as `id`, or undefined for any other draft comment. */
export function droppedComment(review: Review, id: string): DroppedComment | undefined {
  return droppedComments(review).find((d) => d.id === id);
}

/** The kind of finding a comment's text posts as, from its label: issue, question, evidence, or nit,
 * and for any other label, or none, which whooper-submit posts as a suggestion, other. */
export function labelKind(text: string): Finding["kind"] {
  const label = commentLabel(text);
  return label === "issue" ? "caller_visible_bug" : label === "question" || label === "evidence" || label === "nit" ? label : "other";
}

/** whooper draft's arguments for change on run `id`. */
function draftArgs(id: string, change: DraftChange): string[] {
  const args = [id, change.op];
  if ("finding" in change) args.push(change.finding);
  if (change.op === "add") args.push(change.path, change.side, String(change.line));
  if ("text" in change) args.push(change.text);
  if (change.op === "add" && change.fromAsk !== undefined) args.push("--from-ask", String(change.fromAsk));
  if (change.op === "add" && change.fromChat !== undefined) args.push("--from-chat", change.fromChat);
  if (change.op === "add" && change.fromPlace !== undefined) args.push("--from-place", change.fromPlace);
  if (change.op === "dismiss") args.push(change.place);
  return args;
}

/** How many drafts the review carried in from the PR's earlier reviews still apply: each carried
 * comment the drafts include, as whooper status counts them in carried_drafts (src/carried.rs). */
export function carriedApply(review: Review): number {
  return (review.drafts.comments ?? []).filter((c) => c.carried && review.drafts.findings[c.id]?.included).length;
}

/** The draft comments beyond the review's findings that count as findings against approving once
 * included, each as a finding of the kind its text, as it would post, is labeled: the candidates the
 * review left out, a follow-up's replies in the user's threads but a retraction, which post as an
 * issue without a label, and the comments carried in from a finding or candidate of the PR's previous
 * review, labeled by the finding's kind when the text has no label. run_concerns in src/submit.rs counts each
 * but a nit against approving, as it counts findings. One the drafts leave out never posts and counts
 * for nothing. */
export function countedDrafts(review: Review): Finding[] {
  const choice = (id: string) => review.drafts.findings[id];
  const dropped = droppedComments(review)
    .filter((d) => choice(d.id)?.included)
    .map((d) => ({ ...asFinding(d), kind: labelKind(choice(d.id)?.text ?? d.body) }));
  const carried = (review.drafts.comments ?? [])
    .filter((c) => c.origin === "finding" && choice(c.id)?.included)
    .map((c): Finding => {
      const text = choice(c.id)?.text ?? c.text;
      return { ...asAdded(c), kind: commentLabel(text) === null ? (c.kind ?? "other") : labelKind(text) };
    });
  const replies = threadReplies(review)
    .filter((r) => choice(r.id)?.included && r.kind !== "retraction")
    .map((r): Finding => {
      const text = choice(r.id)?.text ?? r.body;
      return { id: r.id, path: r.path ?? "", line: r.line ?? 0, side: "RIGHT", in_diff: true, title: r.title, draft: text, kind: commentLabel(text) === null ? "caller_visible_bug" : labelKind(text) };
    });
  return [...dropped, ...replies, ...carried];
}

/** Whether Whooper judges the review safe to approve: whooper-show's safe_to_approve, as of the page's
 * last read of the review, and since then no draft countedDrafts counts argues against it, as including
 * one changes only the drafts, which the page reads alone. */
export function safeToApprove(shown: Pick<Shown, "safe_to_approve"> | null, review: Review): boolean {
  return !!shown?.safe_to_approve && !countedDrafts(review).some((f) => f.kind !== "nit");
}

/** The IDs of the comments whose fixes whooper submit --with-fixes pushes, as fixes::included in
 * src/fixes.rs picks them: fixed, with a patch, the fix included (fixIncluded) by the drafts, which
 * the page reads apart from the fixes, and the comment included too. */
export function includedFixes(review: Review): string[] {
  const choices = review.drafts.findings;
  return Object.entries(review.fixes.comments)
    .filter(([id, f]) => f.status === "fixed" && f.patch && fixIncluded(review.fixes.comments, choices, id) && choices[id]?.included)
    .map(([id]) => id);
}

/** The IDs of the comments whooper fixes would fix, as fixes::wanted in src/fixes.rs picks them from
 * draft_comments in src/submit.rs: included, not a question or a request for evidence by its text's
 * label, else its kind's, and with no fix, or one that isn't fixed or is stale. */
export function wantedFixes(review: Review): string[] {
  const choice = (id: string) => review.drafts.findings[id];
  const drafts = [
    ...review.findings.findings.map((f) => ({ id: f.id, text: f.draft, kind: f.kind })),
    ...droppedComments(review).map((d) => ({ id: d.id, text: d.body, kind: undefined })),
    ...(review.drafts.comments ?? []).map((c) => ({ id: c.id, text: c.text, kind: c.kind })),
  ];
  return drafts
    .filter(({ id, text, kind }) => {
      const fix = review.fixes.comments[id];
      const label = commentLabel(choice(id)?.text ?? text) ?? kind;
      return choice(id)?.included && label !== "question" && label !== "evidence" && !(fix?.status === "fixed" && fix.stale === false);
    })
    .map(({ id }) => id);
}

/** A candidate the review left out as a draft comment of kind dropped; line 0 for one on no line. */
function asFinding(d: DroppedComment): Finding {
  return { id: d.id, path: d.path, line: d.line ?? 0, side: d.side, in_diff: d.in_diff, title: d.title, draft: d.body, kind: "dropped" };
}

/** The review's draft comments: Whooper's findings, the candidates the review left out, as findings of
 * kind dropped, then the comments the user added on lines of the diff, as findings of kind comment,
 * which DraftThread and the walkthrough show the same way. */
export function draftFindings(review: Review): Finding[] {
  return [...review.findings.findings, ...droppedComments(review).map(asFinding), ...(review.drafts.comments ?? []).map(asAdded)];
}

/** An added comment as a draft comment of kind comment; a carried one whose line is gone has line 0 and
 * is on no line of the diff. */
function asAdded(c: AddedComment): Finding {
  const title = c.origin === "ask" ? "From Ask" : c.origin === "place" ? "Suggested comment" : c.origin === "finding" ? (c.title ?? "From your previous review") : "Your comment";
  return { id: c.id, path: c.path, line: c.line ?? 0, side: c.side, in_diff: c.line !== null, title, draft: c.text, kind: "comment" };
}

/** The comment added as `id`, the user's or an Ask answer's, or undefined for Whooper's finding. */
export function addedComment(review: Review, id: string): AddedComment | undefined {
  return (review.drafts.comments ?? []).find((c) => c.id === id);
}

/** The review's asks in conversations, each oldest first, the conversations in the order they started:
 * whooper-show's, then this session's that it does not list yet, or lists from before its answer. */
export function askThreads(shown: readonly Ask[], asked: readonly Ask[]): Ask[][] {
  const answers = new Map(asked.map((a) => [a.id, a]));
  const listed = shown.map((s) => (askStatus(s) === "answered" ? s : answers.get(s.id) ?? s));
  const all = [...listed, ...asked.filter((a) => !shown.some((s) => s.id === a.id))].sort((a, b) => a.id - b.id);
  const threads = new Map<number, Ask[]>();
  for (const ask of all) threads.set(ask.thread, [...(threads.get(ask.thread) ?? []), ask]);
  return [...threads.values()];
}

/** Conversation `thread`'s newest ask among asks, or null. */
export const lastAsk = (asks: readonly Ask[], thread: number): Ask | null =>
  asks.reduce<Ask | null>((last, a) => (a.thread === thread && (!last || a.id > last.id) ? a : last), null);

/** A run's asks as a new read lists them, keeping the answer so far and the steps an earlier read
 * showed when the new one shows less of the same: a read of the whole review takes a second, so one
 * that started before the answer grew can end after a read of the asks alone, and the answer would
 * shrink and grow again. */
export function keepStreamed(before: readonly Ask[] | undefined, next: Ask[]): Ask[] {
  if (!before) return next;
  return next.map((ask) => {
    const old = before.find((a) => a.id === ask.id);
    if (!old || askStatus(old) !== "asking" || askStatus(ask) !== "asking" || old.started_at !== ask.started_at) return ask;
    const kept = { ...ask };
    if (old.partial && old.partial !== ask.partial && old.partial.startsWith(ask.partial ?? "")) kept.partial = old.partial;
    // One attempt's steps only grow.
    if (old.steps && old.steps.length > (ask.steps?.length ?? 0)) kept.steps = old.steps;
    return kept.partial === ask.partial && kept.steps === ask.steps ? ask : kept;
  });
}

/** How long the action buttons stay disabled after an action's reply, or after an open that arrives
 * in that time: long enough for Prompting Time to open the next item the action moved past. */
export const HOLD_MS = 600;

const message = (error: unknown) => (error instanceof Error ? error.message : String(error));

/** The most of the page's reads (status, reviews, show-review, and draft's read of the drafts) that run
 * at once; another waits for one to end. Prompting Time runs at most MAX_CALLS_IN_FLIGHT of a page's
 * calls at once, and the user's actions go at once beside the reads. */
export const READS_AT_ONCE = 6;

/** How long the page waits for Prompting Time to answer an open_file: a Prompting Time from before
 * open_file drops the message and never answers. One that knows it answers in well under a second. */
export const OPEN_FILE_WAIT_MS = 5_000;
/** How long the page waits for Prompting Time to answer a start: a Prompting Time from before start
 * drops the message and never answers. One that knows it answers once whooper-run starts. */
export const START_WAIT_MS = 5_000;
/** How long Start keeps running whooper check after Prompting Time started whooper-run, every
 * START_RETRY_MS, while whooper check says whooper run is not running: whooper-run takes run.lock
 * within moments of starting, and one that stops at once, as on a bad config, never does. */
export const START_UP_MS = 10_000;
const START_RETRY_MS = 250;

/** Whether a call failed because whooper-run isn't running, as whooper check fails without it. */
export const notRunning = (error: unknown) => message(error).includes("whooper run is not running");
/** How long after the page's check of a review's PR head another may start, as the review opens again
 * or the page gets the focus back. */
export const HEAD_CHECK_MS = 60_000;

/** How long the page gathers changed files after the first one it hears of before it reads again.
 * While reviews run, Prompting Time says files changed every 250 ms or so, and a read of the status
 * can take seconds. */
export const GATHER_MS = 300;
/** How many times a read runs before the page says why it failed, and how long it waits between
 * them, since a read may fail for a moment, as when Whooper's status meets a review rewriting a file. */
export const READ_TRIES = 3;
export const READ_RETRY_MS = 1000;

/** The files in Whooper's state folder that no read prints anything from: what a running review's
 * agent writes as it works (its transcript, output logs, and prompt, and an ask's), the review's log
 * and its steps' logs, the clones and temporary files of a review in head/, base/, and tmp/ (and a
 * session's in sessions/<n>/tmp/, where its agent's tests and package caches write), a review
 * lock's work folder, and Whooper's own logs; the open review's steps, activity.jsonl, and setup.log
 * read alone (ACTIVITY). They change many times a second while reviews run, so
 * the page reads nothing again for them. The Ask queues, asks/queue.json, are read, but only the page
 * changes them, so it reads nothing again for them either. */
export const UNREAD =
  /^chats\/|^runs\/[^/]+\/((head|base|tmp|sessions\/[^/]+\/tmp)(\/|$)|(log\.md|setup\.log|teardown\.log|fetch\.log|activity\.jsonl)$|(.*\/)?([^/]*\.)?(transcript\.jsonl?|stdout\.log|stderr\.log|prompt\.md)$|asks\/\.?queue\.json(\.[^/]*)?$|captures\/\d+\/boxes\.json$)|^locks\/[^/]+\/work(\/|$)|^[^/]+\.log$/;

/** A chat of an Ask conversation on eevee-chat as its host writes it, chats/<id>/chat.json or
 * items.jsonl in Whooper's state folder, a few times a second while its agent works. Its path names no
 * review, so the page reads the open review's asks alone, at once, when that review has chats. The
 * chats' other files, such as the session's transcript, are UNREAD. */
export const CHAT_CHANGED = /^chats\/[0-9a-f]{32}\/\.?(chat\.json|items\.jsonl)(\.[^/]*)?$/;

/** An ask's answer so far, asks/<n>.partial.md in a run's folder, or its steps so far,
 * asks/<n>.steps.txt, or the temporary file whooper ask writes either to first, which it rewrites a
 * few times a second while the agent works. The page reads only the review's asks for them, at once. */
export const ASK_SO_FAR = /^runs\/([^/]+)\/asks\/\.?\d+\.(partial\.md|steps\.txt)(\.[^/]*)?$/;

/** A review's steps, activity.jsonl in its run's folder, which it appends to as it goes, or its
 * setup.log, the Setup step's log. The page reads only the open review's steps for them, at once. */
export const ACTIVITY = /^runs\/([^/]+)\/(activity\.jsonl|setup\.log)$/;

/** The kinds of input that take typed text. */
const TEXT_INPUTS = new Set(["text", "search", "url", "email", "tel", "password", "number"]);

/** Whether `before`, a value of the store, holds the same data as `next`, a value just read. */
const same = <T>(before: T, next: T) => {
  const plain = snapshot(before);
  return keepSame(plain, next) === plain;
};

/**
 * The page's state, read from Whooper through the host with page protocol 2: each read and change
 * calls one of the manifest's actions and returns a promise that settles with what it printed, or
 * rejects with the host's error message. The page shows the route Prompting Time opens, and reads
 * again when files in Whooper's state folder change.
 */
/** Where a move in the queue puts a review (PageStore.moveQueued): before another PR's review, or at
 * the bottom of the queue for null, or after another PR's review; each PR as owner/repo#123. */
export type QueueTo = { before: string | null } | { after: string };

export function createPageStore(link: HostLink) {
  const [state, setState] = createStore<PageState>({
    route: null,
    status: null,
    processes: null,
    span: "today",
    listed: null,
    shown: null,
    review: null,
    sessions: {},
    loadError: null,
    asked: [],
    askQueues: {},
    draftsSaid: null,
    sending: [],
    submitFailure: null,
    notice: null,
  });
  const waiting = new Map<number, { resolve: (json: unknown) => void; reject: (error: Error) => void }>();
  // A reload of the page while a call runs, such as a long Ask, leaves Prompting Time to reply to it
  // later in the new page, so each load numbers its calls from its own start time, above any number
  // the page before it used (unless it made over 1,000 calls a millisecond), and the new page drops
  // that reply rather than take it for one of its own calls.
  let lastId = Date.now() * 1000;

  /** Posts a message that the host answers, with the next id, and settles with the answer; given
   * `wait`, rejects with its `message` once its `ms` pass with no answer, and drops a later one. */
  function request(
    message: { type: "call"; action: string; args: string[] } | { type: "open_url"; url: string } | { type: "open_file"; path: string } | { type: "start" },
    wait?: { ms: number; message: string },
  ): Promise<unknown> {
    const id = ++lastId;
    return new Promise((resolve, reject) => {
      const timer =
        wait &&
        setTimeout(() => {
          waiting.delete(id);
          reject(new Error(wait.message));
        }, wait.ms);
      waiting.set(id, {
        resolve: (json) => (clearTimeout(timer), resolve(json)),
        reject: (error) => (clearTimeout(timer), reject(error)),
      });
      link.post({ version: PROTOCOL_VERSION, ...message, id });
    });
  }

  function call(action: string, args: string[] = []): Promise<unknown> {
    return request({ type: "call", action, args });
  }

  let disposed = false;
  let reading = 0;
  const readTurns: (() => void)[] = [];
  /** Calls a read action once fewer than READS_AT_ONCE reads run, first come, first served. */
  async function readCall(action: string, args: string[] = []): Promise<unknown> {
    if (reading < READS_AT_ONCE) reading++;
    // A read that ends hands its turn to the next, so `reading` counts it all along.
    else await new Promise<void>((go) => readTurns.push(go));
    try {
      return await call(action, args);
    } finally {
      const next = readTurns.shift();
      if (next) next();
      else reading--;
    }
  }

  /** The reads that run now, by what they read, such as status or show-review <run-id>, each with
   * the requests that wait for the one read more after it, or null when none do. */
  const runningReads = new Map<string, { again: (() => void)[] | null }>();
  /**
   * Runs read, which reads what key names, unless a read of key runs already: then the request waits
   * for one more read, which starts when the running one ends and which every request meanwhile
   * shares, since the running one may have started before what changed. So at most one read of each
   * key runs, and the last to end started after the last request. Resolves once a read that started
   * after the request ended; read never rejects.
   */
  function coalesce(key: string, read: () => Promise<void>): Promise<void> {
    const running = runningReads.get(key);
    if (running) return new Promise((resolve) => (running.again ??= []).push(resolve));
    const entry: { again: (() => void)[] | null } = { again: null };
    runningReads.set(key, entry);
    return read().finally(() => {
      runningReads.delete(key);
      const waiting = entry.again;
      if (waiting) void coalesce(key, read).then(() => waiting.forEach((resolve) => resolve()));
    });
  }

  /**
   * What attempt resolves with, run again READ_RETRY_MS after a failure, READ_TRIES times at most,
   * after which it rejects with the last failure. It resolves with null once the page is gone, or
   * after a failure while another read of key waits, since that one reads anew.
   */
  async function retried<T>(key: string, attempt: () => Promise<T>): Promise<T | null> {
    for (let tries = 1; ; tries++) {
      try {
        return await attempt();
      } catch (e) {
        if (disposed || runningReads.get(key)?.again) return null;
        if (tries >= READ_TRIES) throw e;
        await new Promise((wake) => setTimeout(wake, READ_RETRY_MS));
        if (disposed) return null;
      }
    }
  }

  // The open route, kept beside the store, which applies a change only at its next flush, so the
  // reads and calls that follow a change see the new route.
  let route: string | null = null;
  const place = () => placeOf(state.route);
  /** The run the page shows, read from the store, for what the page draws. */
  const shownRun = () => {
    const current = place();
    return current?.kind === "review" ? current.runId : null;
  };
  const openRun = () => {
    const current = placeOf(route);
    return current?.kind === "review" ? current.runId : null;
  };
  const runId = () => {
    const id = openRun();
    if (!id) throw new Error("no review is open");
    return id;
  };

  const readStatus = () =>
    coalesce("status", async () => {
      try {
        const status = (await retried("status", () => readCall("status"))) as WhooperStatus | null;
        // A read that finds what the page shows changes nothing, so no list draws again.
        if (status && !same(state.status, status))
          setState((s) => {
            s.status = status;
          });
      } catch (e) {
        setState((s) => {
          s.loadError = message(e);
        });
      }
    });

  /** Reads what whooper processes lists, for the Processes tab, which reads it as it opens and again
   * for each change of files while it shows. */
  const readProcesses = () =>
    coalesce("processes", async () => {
      try {
        const listed = (await retried("processes", () => readCall("processes"))) as Processes | null;
        if (listed && !same(state.processes, listed))
          setState((s) => {
            s.processes = listed;
          });
      } catch (e) {
        setState((s) => {
          s.loadError = message(e);
        });
      }
    });

  // The span the lists show, kept beside the store as the route is, so a reply for a span the user
  // left is dropped.
  let span: Span = "today";
  function readReviews() {
    const asked = span;
    const key = `reviews ${asked}`;
    return coalesce(key, async () => {
      if (span !== asked) return;
      const since = sinceOf(asked);
      const movedBefore = movesSent;
      try {
        const listed = (await retried(key, () => readCall("reviews", since === null ? [] : ["--since", since]))) as ReviewList | null;
        // A read that a move in the queue overtook may give the queue from before it, which the page
        // already shows moved; the read after the last move gives it.
        if (moving > 0 || movesSent !== movedBefore) return;
        if (!listed || span !== asked || same(state.listed, listed)) return;
        setState((s) => {
          s.listed = listed;
        });
      } catch (e) {
        if (span === asked)
          setState((s) => {
            s.loadError = message(e);
          });
      }
    });
  }

  // The moves in the queue the page sent, how many wait for Whooper's answer, and the chain that sends
  // them one after another, so Whooper applies them in the order the user made them.
  let movesSent = 0;
  let moving = 0;
  let moveChain: Promise<unknown> = Promise.resolve();
  /**
   * Moves pr's waiting review, owner/repo#123, to `to`: before another PR's review, to the bottom of
   * the queue for before null, or after another PR's review. The list shows it at once, in the running
   * round when `to` is next to a review of that round and pr's waits for a later one, as Whooper pulls
   * it in; then whooper queue move saves it, after the moves sent before it. A move that fails puts the
   * list's queue back as it was before it, unless a later move changed it since, and rejects with why;
   * the lists read again once the last move ends, which gives Whooper's queue.
   */
  function moveQueued(pr: string, to: QueueTo): Promise<void> {
    const was = state.listed ? (snapshot(state.listed) as ReviewList) : null;
    const queue = was?.queued ?? [];
    const name = (q: QueuedReview) => `${q.repo}#${q.pr}`;
    const moved = queue.find((q) => name(q) === pr);
    const next = "after" in to ? to.after : to.before;
    if (was && moved) {
      const rest = queue.filter((q) => q !== moved);
      const target = rest.findIndex((q) => name(q) === next);
      const at = target < 0 ? rest.length : "after" in to ? target + 1 : target;
      const joins = moved.when !== "this-round" && rest[target]?.when === "this-round";
      rest.splice(at, 0, joins ? { ...moved, when: "this-round" } : moved);
      setState((s) => {
        s.listed = { ...was, queued: rest };
      });
    }
    movesSent++;
    moving++;
    const mine = movesSent;
    const args = "after" in to ? ["--after", to.after] : to.before === null ? ["--bottom"] : ["--before", to.before];
    const sent = moveChain.then(() => call("queue-move", [pr, ...args, "--json"]));
    moveChain = sent.catch(() => undefined);
    return sent
      .then(
        () => undefined,
        (e) => {
          if (was && movesSent === mine)
            setState((s) => {
              s.listed = was;
            });
          throw e;
        },
      )
      .finally(() => {
        if (--moving === 0) readLists();
      });
  }

  /** Reads Whooper's status and the lists' reviews again, as after anything that may change them. */
  function readLists() {
    void readStatus();
    void readReviews();
  }

  // The runs whose PR details whooper details reads now, for the page's Refresh or on its own.
  const [detailsReads, setDetailsReads] = createSignal<readonly string[]>([]);
  // The runs whose PR details the page read on its own as it opened them, each once a page load.
  const detailsOnOpen = new Set<string>();

  /** Reads run `id`'s PR details from GitHub with whooper details, which saves them in its run folder,
   * then reads the review again for them. */
  async function readDetails(id: string) {
    setDetailsReads((ids) => [...ids, id]);
    try {
      await call("details", [id]);
    } finally {
      setDetailsReads((ids) => ids.filter((_, i) => i !== ids.indexOf(id)));
    }
    await readReview(id);
  }

  // The page's own checks of a review's PR head (whooper sync --run): when each run's last check
  // started, which spaces them out, the runs one runs for now, and when each run's last check that read
  // GitHub ended, which the new-commits line says as "checked just now".
  const headTried = new Map<string, number>();
  const headChecking = new Set<string>();
  const [headChecked, setHeadChecked] = createSignal<Readonly<Record<string, number>>>({});

  /**
   * Reads run `id`'s PR head from GitHub now with whooper sync --run, which saves it as a sync would and
   * fetches a moved head, so the review's new-commits line and what the commits change are as of now,
   * not of the last sync, up to 15 minutes old. One check of a run runs at a time, and another starts
   * only HEAD_CHECK_MS after the last started. It holds no button; once it read GitHub, the status and
   * the review are read again. A failure, or a check that did not read GitHub, as for an earlier
   * review of the PR, shows nothing.
   */
  async function checkHead(id: string, now = Date.now()) {
    const tried = headTried.get(id);
    if (openRun() !== id || headChecking.has(id) || (tried !== undefined && now - tried < HEAD_CHECK_MS)) return;
    headTried.set(id, now);
    headChecking.add(id);
    try {
      // A read of GitHub, so it takes its turn with the page's reads.
      const checked = (await readCall("sync", ["--run", id])) as HeadCheck | null;
      if (!checked?.checked || disposed) return;
      setHeadChecked((all) => ({ ...all, [id]: Date.now() }));
      void readStatus();
      if (openRun() === id) await readReview(id);
    } catch {
      // The next sync reads the head anyway.
    } finally {
      headChecking.delete(id);
    }
  }
  // Coming back to the page checks the open review's head again, once HEAD_CHECK_MS passed.
  const onFocus = () => {
    const id = openRun();
    if (id) void checkHead(id);
  };
  window.addEventListener("focus", onFocus);

  /** Reads the open review, again once it shows, when it waits while the user types (whenNotTyping);
   * what arrives after the user opened another route is dropped. A review whose PR details Whooper
   * never read, such as one a sync couldn't read, gets them read once, so its description shows its
   * images within seconds; the PR tab's Refresh reads them again, and says why when that fails. */
  function readReview(id: string) {
    const key = `show-review ${id}`;
    return coalesce(key, async () => {
      if (openRun() !== id) return;
      try {
        const shown = (await retried(key, () => readCall("show-review", [id]))) as Shown | null;
        if (!shown || openRun() !== id) return;
        if (shown.pr_details === null && shown.run?.repo && !detailsOnOpen.has(id)) {
          detailsOnOpen.add(id);
          void readDetails(id).catch(() => {});
        }
        seedQueues(id, shown.ask_queue);
        whenNotTyping(id, "review", () => {
          // A read that finds what the page shows changes nothing, so nothing draws again.
          shown.asks = keepStreamed(state.shown?.run_id === id ? state.shown.asks : undefined, shown.asks);
          // A review that ended well comes without its steps, which its Steps view read and keeps.
          if (stepsShown === id && shown.activity === undefined && state.shown?.run_id === id) {
            shown.activity = state.shown.activity;
            shown.setup_tail = state.shown.setup_tail;
          }
          if (state.loadError === null && same(state.shown, shown)) return;
          setState((s) => {
            s.shown = shown;
            s.review = reviewOf(shown, s.sessions[id]);
            s.loadError = null;
          });
          advanceShown(id, shown.asks);
        });
      } catch (e) {
        if (openRun() === id)
          setState((s) => {
            s.loadError = message(e);
          });
      }
    });
  }

  /**
   * Reads only the open review's asks, as whooper show --asks lists them, for an answer that streams
   * in: the whole review takes a second to read, and the answer so far changes a few times a second.
   * It shows at once, even while the user types in a box: only the Ask panel's answer grows, which
   * moves no box, as the panel's question box sits below its conversation and the review beside it.
   */
  function readAsks(id: string) {
    return coalesce(`asks ${id}`, async () => {
      if (openRun() !== id) return;
      try {
        const read = (await readCall("show-review", [id, "--asks"])) as { asks: Ask[]; chats?: AskChat[] } | null;
        if (!read || openRun() !== id || state.shown?.run_id !== id) return;
        const asks = keepStreamed(state.shown.asks, read.asks);
        const chats = read.chats ?? [];
        if (same(state.shown.asks, asks) && same(state.shown.chats ?? [], chats)) return;
        setState((s) => {
          if (!s.shown) return;
          s.shown.asks = asks;
          s.shown.chats = chats;
        });
        advanceShown(id, asks);
      } catch {
        // The next change of the answer, or the review's read once it ends, reads the asks again.
      }
    });
  }

  // The review whose Steps view shows (watchSteps), whose steps the page reads though it ended.
  let stepsShown: string | null = null;
  /** Whether the open review's steps are read as activity.jsonl or setup.log change: while it runs or
   * once it failed, which whooper show lists them for, and while its Steps view shows. */
  const followsSteps = (id: string) => stepsShown === id || (state.shown?.run_id === id && state.shown.outcome !== "reviewed" && state.shown.outcome !== "not_reviewed");

  /** Reads only the open review's steps and the end of its setup.log, as whooper show --activity
   * lists them, as a running review's steps grow: the whole review takes a second to read. */
  function readActivity(id: string) {
    return coalesce(`activity ${id}`, async () => {
      if (openRun() !== id) return;
      try {
        const read = (await readCall("show-review", [id, "--activity"])) as Pick<Shown, "activity" | "setup_tail"> | null;
        if (!read || openRun() !== id || state.shown?.run_id !== id) return;
        if (same(state.shown.activity, read.activity) && state.shown.setup_tail === read.setup_tail) return;
        setState((s) => {
          if (!s.shown) return;
          s.shown.activity = read.activity;
          s.shown.setup_tail = read.setup_tail;
        });
      } catch {
        // The next change of the steps, or the review's read once it ends, reads them again.
      }
    });
  }

  /** Runs whooper ask with args for the Ask panel, about run `id`, and keeps the ask it saved until
   * whooper-show lists it, unless the user opened another route meanwhile. When it fails, it reads the
   * review again before it rejects, so the panel knows whether whooper ask saved the ask as failed,
   * which then says why with Retry, or refused before it started. */
  async function askInRun(id: string, args: string[]): Promise<Ask> {
    const saved = await askOrChat(id, args);
    if ("chat" in saved) throw new Error("whooper ask started an Ask conversation where the page asked for a saved ask");
    return saved;
  }

  /** askInRun, for a question whooper ask starts as an Ask conversation on eevee-chat instead, as it
   * does for every conversation the user starts (an older Whooper saved an ask): then it reads the
   * review's asks again, so the chat shows, and resolves with its id. */
  async function askOrChat(id: string, args: string[]): Promise<Ask | StartedChat> {
    let saved: Ask | StartedChat;
    try {
      saved = (await holdingAsk(() => call("ask", args))) as Ask | StartedChat;
    } catch (e) {
      if (openRun() === id) await readReview(id);
      throw e;
    }
    if ("chat" in saved) {
      if (openRun() === id) await readAsks(id);
      return { chat: saved.chat };
    }
    setState((s) => {
      if (openRun() !== id) return;
      s.asked = [...s.asked.filter((a) => a.id !== saved.id), saved];
    });
    return saved;
  }

  // The Ask panel's queues (AskQueue). The page sends each queued follow-up itself, and only saves
  // the list with whooper ask --queue, so it lasts past a reload of the page. The plain copies here
  // decide, by run and then by conversation; state.askQueues only draws them, since the store applies
  // a write at its next flush.
  const askQueues = new Map<string, Map<number, AskQueue>>();
  let queuedIds = 0;
  const queuedAsk = (question: string): QueuedAsk => ({ id: ++queuedIds, question });
  // The conversations, by "<run> <thread>", where the user edits a queued follow-up, which send none meanwhile.
  const editingQueue = new Set<string>();
  // Each run's last save of a queue, which the next waits for, so the saves reach whooper ask in order.
  const queueSaves = new Map<string, Promise<void>>();

  const queueOf = (run: string, thread: number) => askQueues.get(run)?.get(thread);

  /** Changes conversation `thread`'s queue in run `run`, making an empty one first when it has none,
   * and draws it. */
  function changeQueue(run: string, thread: number, change: (queue: AskQueue) => void) {
    const runs = askQueues.get(run) ?? askQueues.set(run, new Map()).get(run)!;
    const queue = runs.get(thread) ?? { queued: [], sending: null, refused: null, seen: 0, saveFailed: null };
    change(queue);
    runs.set(thread, queue);
    const drawn = structuredClone(queue);
    setState((s) => {
      (s.askQueues[run] ??= {})[thread] = drawn;
    });
  }

  /** Takes the queues whooper show read from asks/queue.json the first time the page reads run `run`
   * this page load; after that the page's own are the newer, since it alone changes them. */
  function seedQueues(run: string, read: Record<string, string[]> | undefined) {
    if (askQueues.has(run)) return;
    askQueues.set(run, new Map());
    for (const [thread, questions] of Object.entries(read ?? {})) changeQueue(run, Number(thread), (q) => (q.queued = questions.map(queuedAsk)));
  }

  /** Saves conversation `thread`'s queue with whooper ask --queue, as it stands once the save before
   * it ended. */
  function saveQueue(run: string, thread: number) {
    const save = (queueSaves.get(run) ?? Promise.resolve()).then(async () => {
      const questions = queueOf(run, thread)?.queued.map((q) => q.question) ?? [];
      try {
        await call("ask", [run, "--queue", String(thread), ...questions.flatMap((q) => ["--queued", q]), "--json"]);
        changeQueue(run, thread, (q) => (q.saveFailed = null));
      } catch (e) {
        changeQueue(run, thread, (q) => (q.saveFailed = message(e)));
      }
    });
    queueSaves.set(run, save);
  }

  /** The open review's asks as the Ask panel shows them, or null when run `run` is not the one shown. */
  const shownAsks = (run: string) => (state.shown?.run_id === run ? askThreads(state.shown.asks, state.asked).flat() : null);

  /** Run `run`'s asks as whooper show reads them now, or as the page shows them when the read fails. */
  async function asksNow(run: string): Promise<Ask[]> {
    try {
      return ((await readCall("show-review", [run, "--asks"])) as { asks: Ask[] }).asks;
    } catch {
      return shownAsks(run) ?? [];
    }
  }

  /**
   * Asks conversation `thread`'s next queued follow-up in run `run`, as the run's asks `asks` stand,
   * once the conversation's last ask is answered or stopped, none of the page's calls in it runs, and
   * the user edits none of its queue. A last ask that failed, was interrupted, or the user stopped,
   * or a follow-up that whooper ask refused, pauses the queue: then only `resume`, the user's Resume
   * or Send now, asks it. So Stop, and Esc, which presses it, end one answer and start none.
   */
  function advance(run: string, thread: number, asks: readonly Ask[], resume = false) {
    const queue = queueOf(run, thread);
    if (!queue || queue.sending || queue.queued.length === 0 || editingQueue.has(`${run} ${thread}`)) return;
    const last = lastAsk(asks, thread);
    if ((last?.id ?? 0) < queue.seen) return;
    const status = last ? askStatus(last) : null;
    if (status === "asking") return;
    if (!resume && (queue.refused !== null || status === "failed" || status === "interrupted" || status === "stopped")) return;
    const next = queue.queued[0];
    changeQueue(run, thread, (q) => {
      q.queued = q.queued.slice(1);
      q.refused = null;
    });
    saveQueue(run, thread);
    void askFollowUp(run, thread, next, asks);
  }

  /** Advances each queue of run `run` as the asks the page shows of it, `shown`, now stand. */
  function advanceShown(run: string, shown: readonly Ask[]) {
    const asks = askThreads(shown, state.asked).flat();
    for (const thread of askQueues.get(run)?.keys() ?? []) advance(run, thread, asks);
  }

  /** Advances conversation `thread`'s queue in run `run` as whooper show reads its asks now, after a
   * call of the page in it ended; a conversation with nothing queued reads nothing. */
  async function advanceAfter(run: string, thread: number) {
    if (!queueOf(run, thread)?.queued.length) return;
    const asks = await asksNow(run);
    changeQueue(run, thread, (q) => (q.seen = Math.max(q.seen, lastAsk(asks, thread)?.id ?? 0)));
    advance(run, thread, asks);
  }

  /** Asks `item` as a follow-up in conversation `thread` of run `run`, whose asks were `asks`. One
   * whooper ask refused before it started goes back first in the queue, which then waits for Resume.
   * Then the queue sends its next, as advance says. */
  async function askFollowUp(run: string, thread: number, item: QueuedAsk, asks: readonly Ask[]) {
    const after = Math.max(0, ...asks.map((a) => a.id));
    changeQueue(run, thread, (q) => (q.sending = { question: item.question, after }));
    let refusal: string | null = null;
    try {
      await askInRun(run, [run, item.question, "--thread", String(thread), "--json"]);
    } catch (e) {
      refusal = message(e);
    }
    const now = await asksNow(run);
    const refused = refusal !== null && !now.some((a) => a.thread === thread && a.id > after);
    changeQueue(run, thread, (q) => {
      q.sending = null;
      q.seen = Math.max(q.seen, lastAsk(now, thread)?.id ?? 0);
      if (refused) {
        q.queued = [item, ...q.queued];
        q.refused = refusal;
      }
    });
    if (refused) saveQueue(run, thread);
    advance(run, thread, now);
  }

  /** Starts whooper swarm's agents on the open review, each an ask that tries to break the PR from one
   * angle, then reads the asks again, so their conversations show; resolves with the asks it started. */
  async function startSwarm(): Promise<SwarmStarted> {
    const id = runId();
    try {
      return (await call("swarm", [id, "--json"])) as SwarmStarted;
    } finally {
      if (openRun() === id) await readAsks(id);
    }
  }

  /** Starts whooper fixes on the open review, an agent that fixes the included comments with no fix
   * yet, then reads the review again, so the fix job and its conversation show; resolves with what it
   * started. */
  async function startFixes(): Promise<FixesStarted> {
    const id = runId();
    try {
      return (await call("fixes", [id, "--json"])) as FixesStarted;
    } finally {
      if (openRun() === id) await readReview(id);
    }
  }

  /** Starts whooper capture on the open review, an agent that shows what the change does by running
   * it, then reads the review again, so the capture and its conversation show; resolves with what it
   * started. */
  async function startCapture(): Promise<CaptureStarted> {
    const id = runId();
    try {
      return (await call("capture", [id, "--json"])) as CaptureStarted;
    } finally {
      if (openRun() === id) await readReview(id);
    }
  }

  /** Stops ask `ask` of the open review while its agent answers; whooper ask saves it stopped, with its
   * answer so far and steps, and the asks are read again. Rejects with why it could not stop it. */
  async function stopAsk(ask: number) {
    const id = runId();
    try {
      await call("ask", [id, "--stop", String(ask), "--json"]);
    } finally {
      if (openRun() === id) await readAsks(id);
    }
  }

  /** Starts ask `ask`'s stalled agent again in its session (whooper ask --resume), keeping its
   * answer so far and steps; its watchdog takes the request within seconds. */
  async function resumeAsk(ask: number) {
    const id = runId();
    try {
      await call("ask", [id, "--resume", String(ask), "--json"]);
    } finally {
      if (openRun() === id) await readAsks(id);
    }
  }

  function readDrafts(id: string) {
    return coalesce(`draft ${id}`, async () => {
      if (openRun() !== id) return;
      try {
        const drafts = (await readCall("draft", [id])) as Drafts;
        whenNotTyping(id, "drafts", () => {
          if (state.review?.run_id === id && !same(state.review.drafts, drafts)) setDrafts(id, drafts);
        });
      } catch {
        // whooper-show reads the drafts again on the next change.
      }
    });
  }

  // A read of the review on screen that arrives while the user types in a box that holds text, or
  // composes text with an input method, waits until the focus leaves the box: drawing it could move
  // the box, as the diff does a line's comments when it draws their file again, which takes the
  // focus, the caret, and the composition with it. What the user's own actions return shows at once.
  // A review's read holds its drafts, so it replaces a waiting read of the drafts.
  let waitingReads: { kind: "review" | "drafts"; show: () => void }[] = [];
  let composing = false;
  function typing() {
    // A box keeps the focus in the page while the user works in Prompting Time's window.
    const box = document.hasFocus() ? document.activeElement : null;
    // The find bar sits over the page, so drawing a read can't move it, and its matches follow the read.
    if (box instanceof HTMLElement && box.closest("[data-find-bar]")) return false;
    if (box instanceof HTMLElement && box.isContentEditable) return true;
    const typed = box instanceof HTMLTextAreaElement || (box instanceof HTMLInputElement && TEXT_INPUTS.has(box.type));
    return typed && (composing || box.value !== "");
  }
  /** Shows a read of run id's review or drafts now, unless it would replace the review on screen while the user types. */
  function whenNotTyping(id: string, kind: "review" | "drafts", show: () => void) {
    if (state.shown?.run_id !== id || !typing()) return show();
    const kept = kind === "review" ? [] : waitingReads.filter((waiting) => waiting.kind === "review");
    waitingReads = [...kept, { kind, show }];
  }
  function showWaitingReads() {
    if (typing()) return;
    const waiting = waitingReads;
    waitingReads = [];
    for (const read of waiting) read.show();
  }
  const stopWatchingTyping = (() => {
    // The focus leaves one element before it reaches the next, so the check waits for it to land.
    const left = () => setTimeout(showWaitingReads);
    const composed = (event: Event) => {
      composing = event.type === "compositionstart";
      if (!composing) left();
    };
    document.addEventListener("focusout", left);
    window.addEventListener("blur", left);
    document.addEventListener("compositionstart", composed);
    document.addEventListener("compositionend", composed);
    return () => {
      document.removeEventListener("focusout", left);
      window.removeEventListener("blur", left);
      document.removeEventListener("compositionstart", composed);
      document.removeEventListener("compositionend", composed);
    };
  })();

  // Each run's draft writes run one after another, each from the drafts the one before it printed.
  // Two writes that overlap would each start from the drafts the page last read, so the second would
  // drop what the first saved, and a reply that came back out of order would draw older drafts.
  const draftWrites = new Map<string, Promise<Drafts | null>>();

  /** Runs whooper draft on run `id` once the run's writes before it end, with the change `make` builds
   * from the drafts the last of them printed, or from the drafts the page shows when none runs (null
   * once another review is open); draws
   * and resolves with the drafts it prints. A write that failed leaves the next to start from the
   * drafts the page shows. */
  function writeDraft(id: string, make: (drafts: Drafts | null) => DraftChange): Promise<Drafts> {
    const before = draftWrites.get(id) ?? Promise.resolve(null);
    const write = before.then(async (last) => {
      const change = make(last ?? (state.review?.run_id === id ? snapshot(state.review.drafts) : null));
      const drafts = (await call("draft", draftArgs(id, change))) as Drafts;
      setDrafts(id, drafts);
      return drafts;
    });
    const settled = write.catch(() => null);
    draftWrites.set(id, settled);
    void settled.then(() => {
      if (draftWrites.get(id) === settled) draftWrites.delete(id);
    });
    return write;
  }

  function setDrafts(id: string, drafts: Drafts) {
    setState((s) => {
      if (s.review?.run_id === id) s.review.drafts = drafts;
    });
  }

  // While an action the user pressed runs, and for HOLD_MS after its reply, the page holds every
  // action button disabled. Prompting Time may open the next item in that time, and an open in that
  // time holds them HOLD_MS more, so a second click can't act on the item it opened. Ask, which can
  // take Whooper's agent a long time, holds no button while it runs, not even another Ask, since
  // whooper ask runs several at once, and holds every action button for HOLD_MS after its reply. The
  // plain variables decide; the signals only draw, since the store applies a write at its next flush.
  const [held, setHeld] = createSignal(false);
  let running = 0;
  let release: ReturnType<typeof setTimeout> | undefined;
  function holdFor(ms: number) {
    clearTimeout(release);
    release = setTimeout(() => {
      release = undefined;
      setHeld(false);
    }, ms);
  }
  /** Runs work holding every action button, until it replies or, when given, until `until` resolves. */
  async function holding<T>(work: () => Promise<T>, until?: Promise<void>): Promise<T> {
    running++;
    clearTimeout(release);
    release = undefined;
    setHeld(true);
    let ended = false;
    const end = () => {
      if (ended) return;
      ended = true;
      if (--running === 0) holdFor(HOLD_MS);
    };
    void until?.then(end);
    try {
      return await work();
    } finally {
      end();
    }
  }
  /** Runs work holding no button, then holds every action button HOLD_MS after its reply. */
  async function holdingAsk<T>(work: () => Promise<T>): Promise<T> {
    try {
      return await work();
    } finally {
      // An action still running starts the hold when it ends.
      if (running === 0) {
        setHeld(true);
        holdFor(HOLD_MS);
      }
    }
  }

  // The reviews whose submit runs, by run, each with what takes it back to the list once Prompting
  // Time says whooper-submit claimed it; and the run the page last went back from that way, whose row's
  // neighbor the list focuses.
  const accepting = new Map<string, () => void>();
  let returnedFrom: string | null = null;
  // Which submit's word the notice holds, so a later one's is not overwritten by an earlier reply.
  let noticeOf: object | null = null;
  function sayNotice(owner: object, line: Line) {
    if (noticeOf !== owner) return;
    setState((s) => {
      s.notice = line;
    });
  }

  /** The list a review belongs to: that of its PR's newest review, as whooper-reviews or the 30 days
   * whooper-status lists say: Past reviews once the user removed it, else Reviews, which an earlier
   * review, no row of either, opens from through the newest's version menu; Reviews for a review
   * neither lists. */
  function listOf(runId: string): "reviews" | "past" {
    const listed = state.listed?.reviews.find((review) => review.run_id === runId);
    if (listed) return listed.item ? "reviews" : "past";
    const reviews = state.status?.reviews ?? [];
    const review = reviews.find((r) => r.run_id === runId);
    if (!review) return "reviews";
    const newest = reviews.find((r) => r.repo === review.repo && r.pr === review.pr) ?? review;
    return newest.removed_by_user ? "past" : "reviews";
  }
  /** The route of the list a review belongs to, which Back to the list opens. */
  const listRoute = (runId: string) => (listOf(runId) === "past" ? "/past" : "/");

  /** Shows route: a review starts clean, with nothing this session added, and reads its record. The
   * route already open, as when the user opens the same row again, only reads again, which keeps what
   * the user typed. */
  function open(next: string) {
    if (release !== undefined) holdFor(HOLD_MS);
    if (next === route) {
      readAgain(null);
      return;
    }
    route = next;
    waitingReads = [];
    setState((s) => {
      s.route = next;
      s.shown = null;
      s.review = null;
      s.loadError = null;
      s.asked = [];
      s.draftsSaid = null;
      // A review the user opens after an approval ended leaves its word behind; one still posting
      // keeps it, for the list to show when the user comes back.
      if (placeOf(next)?.kind === "review" && s.notice && !("pending" in s.notice)) s.notice = null;
    });
    const id = openRun();
    readLists();
    if (placeOf(next)?.kind === "processes") void readProcesses();
    // The check of the PR's head waits for the review's read, so opening many reviews in a row checks
    // only the one still open once its read ends.
    if (id) void readReview(id).then(() => checkHead(id));
  }

  /** Reads again what the files bear on: the lists always, and the open review when one of its run's
   * files changed, only its drafts when they alone did, which keeps the diff as it is; null stands
   * for any file. */
  function readAgain(files: Iterable<string> | null) {
    readLists();
    if (placeOf(route)?.kind === "processes") void readProcesses();
    const id = openRun();
    if (!id) return;
    const mine = files === null ? null : [...files].filter((file) => file.startsWith(`runs/${id}/`));
    if (mine !== null && mine.length === 0) return;
    if (mine !== null && mine.every((file) => file === `runs/${id}/drafts.json`)) void readDrafts(id);
    else void readReview(id);
  }

  // The changed files the page heard of since the first of a burst, null when any may have changed,
  // or undefined when none wait; it reads again for them GATHER_MS after the first.
  let gathered: Set<string> | null | undefined;
  let gathering: ReturnType<typeof setTimeout> | undefined;
  /** Reads again what changed files bear on, once for all those that change in GATHER_MS, skipping
   * those no read prints anything from. */
  function filesChanged(files: string[] | null) {
    // whooper-submit claims submit.json, saying posting, once the user confirmed and before it posts:
    // that review goes back to the list now, which reads everything again as it opens.
    const claimed = files === null ? [] : [...accepting].filter(([id]) => files.includes(`runs/${id}/submit.json`));
    for (const [, leave] of claimed) leave();
    if (claimed.length > 0) return;
    // The open review's answer so far reads its asks alone, at once; another review's reads nothing.
    const open = openRun();
    if (open && files?.some((file) => ASK_SO_FAR.exec(file)?.[1] === open)) void readAsks(open);
    if (open && state.shown?.run_id === open && state.shown.chats?.length && files?.some((file) => CHAT_CHANGED.test(file))) void readAsks(open);
    if (open && followsSteps(open) && files?.some((file) => ACTIVITY.exec(file)?.[1] === open)) void readActivity(open);
    const read = files === null ? null : files.filter((file) => !UNREAD.test(file) && !ASK_SO_FAR.test(file));
    if (read?.length === 0) return;
    if (gathered === undefined)
      gathering = setTimeout(() => {
        const files = gathered!;
        gathered = undefined;
        readAgain(files);
      }, GATHER_MS);
    if (read === null) gathered = null;
    else if (gathered !== null) gathered = new Set([...(gathered ?? []), ...read]);
  }

  const stop = link.listen((data) => {
    const host = readHostMessage(data);
    if (!host) return;
    switch (host.type) {
      case "open":
        open(host.route);
        break;
      case "changed":
        filesChanged(host.files);
        break;
      case "theme":
        applyTheme(host.mode);
        break;
      case "result":
      case "error": {
        const request = host.reply_to === undefined ? undefined : waiting.get(host.reply_to);
        if (!request) return;
        waiting.delete(host.reply_to!);
        if (host.type === "error") request.reject(new CallError(host.message, { stage: host.stage, exit_code: host.exit_code, stderr: host.stderr }));
        else request.resolve(host.json);
        break;
      }
    }
  });

  /** The open review as whooper-status lists it, or null before the status arrives or once the review
   * is older than the reviews it lists. */
  const entry = (): StatusReview | null => state.status?.reviews.find((review) => review.run_id === shownRun()) ?? null;
  /** Every run of the open review's PR that whooper-status lists, oldest first, so the first is Review 1. */
  const versions = (): StatusReview[] => {
    const open = entry();
    if (!open) return [];
    // A review of local work's versions are the reviews of the same checkout's branch.
    const same = (review: StatusReview) =>
      open.local ? review.local?.path === open.local.path && review.local?.branch === open.local.branch : review.pr === open.pr;
    return state.status!.reviews.filter((review) => review.repo === open.repo && same(review)).reverse();
  };
  /** Whether the open review is of local work (whooper review-local-work), which has no PR to submit
   * to and only shows here, read-only, since the agent that ran it reads its results. */
  const isLocal = () => !!(entry()?.local ?? (state.shown?.run_id === shownRun() ? state.shown?.run?.local : null));
  /** Whether a newer run of the PR supersedes the open one, which then only shows. */
  const earlier = () => {
    const all = versions();
    return all.length > 0 && all[all.length - 1].run_id !== shownRun();
  };

  const printedText = (printed: unknown) => (typeof printed === "string" ? printed.trim() : JSON.stringify(printed));

  /** Runs an action, holding the action buttons, and reads the lists again; resolves with what it printed. */
  async function act(action: string, args: string[]): Promise<string> {
    const printed = await holding(() => call(action, args));
    readLists();
    return printedText(printed);
  }

  /** Runs action, post-review or mark-posted, on run `id`, whose submit pushed the fixes and then
   * failed to post the review, and reads the lists, the review, and the processes again. */
  async function actOnUnposted(action: "post-review" | "mark-posted", id: string): Promise<string> {
    try {
      return await act(action, [id]);
    } finally {
      if (openRun() === id) void readReview(id);
      if (placeOf(route)?.kind === "processes") void readProcesses();
    }
  }

  /** Runs action on what the Processes tab lists, then reads the status and the processes again, so
   * what it ended leaves the tab; resolves with what it printed and rejects with why it refused. */
  async function actOnProcesses(action: "processes-act" | "cleanup", args: string[]): Promise<string> {
    try {
      return printedText(await call(action, args));
    } finally {
      await Promise.all([readStatus(), readProcesses()]);
    }
  }

  /** Runs action on runs with one call, the run ID alone for one and --item for each of several, and
   * resolves with what the action printed for each run or why it refused, in order. A call that fails
   * as a whole, as one run's refusal does, fails for each run. */
  async function actOnCall(action: string, runs: readonly string[], flags: string[]): Promise<Outcome[]> {
    const args = runs.length === 1 ? [runs[0], ...flags] : [...runs.flatMap((id) => ["--item", id]), ...flags];
    try {
      const printed = await call(action, args);
      if (runs.length === 1) return [{ id: runs[0], printed: printedText(printed) }];
      const results = (printed as BatchResults).results;
      return runs.map((id) => {
        const result = results.find((r) => r.item === id);
        if (result && "result" in result) return { id, printed: result.result };
        return { id, error: result?.error ?? `${action} printed nothing for ${id}` };
      });
    } catch (e) {
      return runs.map((id) => ({ id, error: message(e) }));
    }
  }

  /** Runs action on every run in ids, holding the action buttons until it ends, then reads the lists
   * once and resolves with what the action printed for each run or why it refused, in order. Prompting
   * Time passes at most MAX_CALL_ARGS arguments to one call, so the runs go in calls of as many as fit,
   * one after another, such as 32, 32, and 18 for "Remove all 82"; after each call but the last,
   * progress hears how many runs it has acted on of how many. */
  async function actOn(
    action: "park" | "done" | "stop" | "remove" | "retry" | "review-anyway" | "start-now" | "unqueue",
    ids: readonly string[],
    flags: string[] = [],
    progress?: (done: number, total: number) => void,
  ): Promise<Outcome[]> {
    const size = Math.floor((MAX_CALL_ARGS - flags.length) / 2);
    const outcomes = await holding(async (): Promise<Outcome[]> => {
      const all: Outcome[] = [];
      for (let start = 0; start < ids.length; start += size) {
        all.push(...(await actOnCall(action, ids.slice(start, start + size), flags)));
        if (all.length < ids.length) progress?.(all.length, ids.length);
      }
      return all;
    });
    // The call returns with the lists read again, so a row goes from what the action is doing straight
    // to what Whooper now lists, such as "Rerun starting…", never back to what it said before.
    await Promise.all([readStatus(), readReviews()]);
    return outcomes;
  }

  /** Asks for a whole round now with whooper check, which returns once the round started the reviews
   * that may start, a minute or more as it reads GitHub and Slack, and resolves with what it started.
   * It opens nothing in Prompting Time, so it holds no button but Check now. */
  async function check(): Promise<string> {
    const printed = await call("check");
    readLists();
    return printedText(printed);
  }

  /** Asks Prompting Time to start whooper-run, as its Start does, which does nothing while it runs.
   * Rejects with Prompting Time's refusal, such as "Prompting Time did not start Whooper: Missing gh.",
   * or after START_WAIT_MS without an answer. */
  async function start(): Promise<void> {
    await request(
      { type: "start" },
      { ms: START_WAIT_MS, message: "Prompting Time didn't answer. It may be older than Whooper's page: quit and reopen Prompting Time after updating it." },
    );
  }

  /** check, once whooper-run, which Prompting Time just started, holds run.lock, which whooper check
   * needs. Rejects when whooper-run still isn't running after START_UP_MS. */
  async function checkOnceRunning(): Promise<string> {
    const deadline = Date.now() + START_UP_MS;
    for (;;) {
      try {
        return await check();
      } catch (e) {
        if (!notRunning(e)) throw e;
        if (Date.now() >= deadline) {
          throw new Error("Prompting Time started whooper-run, but it isn't running; it may have stopped at once. Whooper's Logs in Prompting Time say why.");
        }
        await new Promise((go) => setTimeout(go, START_RETRY_MS));
      }
    }
  }

  return {
    state,
    place,
    entry,
    isLocal,
    versions,
    earlier,
    /** Reads review `id`'s steps for its Steps view, and again as they change until the returned
     * function says the view closed. */
    watchSteps(id: string) {
      stepsShown = id;
      void readActivity(id);
      return () => {
        if (stepsShown === id) stepsShown = null;
      };
    },
    /** Whether the action buttons are disabled: while an action other than Ask or a round runs, and for HOLD_MS
     * after any action's reply, Ask's too. */
    held,
    /** held, read at once rather than at the signal's next flush, for a click handler that must not
     * send a second call while the first runs. */
    heldNow: () => running > 0 || release !== undefined,
    /** Shows session n's overview, walkthrough, and examples in the open review with several
     * sessions; its comments stay the merged ones. */
    showSession: (n: number) => {
      const shown = state.shown ? snapshot(state.shown) : null;
      if (!shown) return;
      setState((s) => {
        s.sessions[shown.run_id] = n;
        s.review = reviewOf(shown, n);
      });
    },
    /** Whether the open review takes no more changes: submitted, its fixes pushed but the review not
     * posted, which whooper-submit won't submit again, or superseded by a newer run. */
    // A review of local work only shows here: the agent that ran whooper review-local-work acts on it.
    locked: () => isLocal() || state.shown?.submitted != null || state.shown?.unposted != null || earlier(),
    ready: () => link.post({ version: PROTOCOL_VERSION, type: "ready" }),
    /** Shows another route, as a link inside the page does. */
    open,
    listOf,
    listRoute,
    /** The run the page last went back to the list from after approving it, once: the list focuses
     * the row after its row. */
    takeReturned: () => {
      const id = returnedFrom;
      returnedFrom = null;
      return id;
    },
    /** Clears the lists' word on the last approval, as a list's own action does when it starts. */
    clearNotice: () => {
      noticeOf = null;
      setState((s) => {
        s.notice = null;
      });
    },
    /** Reads the open review's PR details from GitHub again, with whooper details, which saves them
     * in its run folder, then reads the review again for them. Holds no other button: it changes
     * nothing on GitHub or in the review. */
    refreshDetails: () => readDetails(runId()),
    /** Whether whooper details reads the open review's PR details now, as on Refresh or as the review
     * opened without them. */
    readingDetails: () => {
      const id = shownRun();
      return id !== null && detailsReads().includes(id);
    },
    /** Image index of the open review's PR description, as Whooper saved it: a data URL, and the
     * saved file's path for Open in Preview. */
    descriptionImage: async (index: number) => (await readCall("show-review", [runId(), "--image", String(index)])) as SavedImage,
    /** Lines start to end of path, a file the open review changes, at its head commit, for Show more lines. */
    fileLines: async (path: string, start: number, end: number) =>
      (await readCall("show-review", [runId(), "--file", path, "--side", "head", "--lines", `${start}-${end}`])) as FileLines,
    /** Changes the open review's drafts with whooper draft, after the draft writes before it. */
    changeDraft: (change: DraftChange) => writeDraft(runId(), () => change),
    /** Sets the open review's message to what `build` makes of the message as the draft write before
     * it saved it, or as the page last read it when no write runs. The decision's box and the Ask
     * panel both write the message, so a note typed in the box and an answer added in the same click
     * both stay. */
    changeMessage: (build: (message: string) => string) =>
      writeDraft(runId(), (drafts) => {
        if (!drafts) throw new Error("Another review opened before the message saved.");
        return { op: "message", text: build(drafts.message) };
      }),
    /** Reads the open review's posted message from GitHub now, with whooper review-message show,
     * before the user edits it, so an edit starts from GitHub's copy. */
    readPostedMessage: async () => (await readCall("review-message", [runId()])) as PostedMessage,
    /** Asks Prompting Time to replace the posted review's message on GitHub with text, which it does
     * only after the user confirms; `was` is what readPostedMessage printed, so whooper refuses, with
     * exit 13, a message that changed on GitHub since. Resolves with what it printed. */
    editPostedMessage: async (text: string, was: string) =>
      String(await holding(() => call("edit-review-message", [runId(), "--was", was, text]))).trim(),
    /** Asks Prompting Time to post text as a comment on the open review's PR, which it does only after
     * the user confirms, for a review submitted without a message, which GitHub can't add one to.
     * Resolves with what it printed. */
    commentOnPr: async (text: string) => String(await holding(() => call("comment-on-pr", [runId(), text]))).trim(),
    /** Reads the open review's decision from Whooper and the PR's head from GitHub now, with whooper
     * review-decision show, before the user approves, so the page says which commit it approves. */
    readDecision: async () => (await readCall("review-decision", [runId()])) as ReviewDecision,
    /** Asks Prompting Time to approve the open review's PR with a new review at head, the PR's head
     * readDecision read, with the message when there is one, which it does only after the user
     * confirms; whooper refuses, with exit 13, a head that moved since. Resolves with what it printed. */
    approveReview: async (head: string, message: string) =>
      String(await holding(() => call("approve-review", [runId(), "--head", head, ...(message.trim() ? ["--message", message] : [])]))).trim(),
    /** Asks Prompting Time to withdraw the open review's approval with message, which it does only
     * after the user confirms: whooper dismisses it, or requests changes when GitHub refuses that.
     * Resolves with what it printed, which says which it did. */
    withdrawApproval: async (message: string) => String(await holding(() => call("withdraw-approval", [runId(), "--message", message]))).trim(),
    /** Asks Prompting Time to run whooper-submit, which it does only after the user confirms, with
     * flags such as --approve-anyway that the user chose after the page asked or after a refusal.
     * The review goes back to the list as Back to the list does once Prompting Time says
     * whooper-submit claimed submit.json, which it does once the user confirmed and its checks
     * passed, or once it replies if it never says; its row says "Sending…" and `notice` says it
     * posts, then what it did. When posting then fails, the review opens again with why, if the
     * user is still on that list, else `notice` says why; its drafts stay as they were either way.
     * It rejects, staying on the review, when it fails before the claim, as on a refusal or a
     * cancel. */
    submit: async (flags: string[] = []) => {
      const id = runId();
      const review = state.review?.run_id === id ? state.review : null;
      const approval = review?.drafts.event === "APPROVE";
      const name = review ? `${review.repo}#${review.pr}` : id;
      const route = state.route;
      setState((s) => {
        s.submitFailure = null;
      });
      const owner = {};
      let left = false;
      let leaving!: () => void;
      const gone = new Promise<void>((resolve) => (leaving = resolve));
      const leave = () => {
        if (left) return;
        left = true;
        accepting.delete(id);
        leaving();
        noticeOf = owner;
        setState((s) => {
          s.sending = [...s.sending, id];
        });
        sayNotice(owner, { pending: approval ? `Posting approval for ${name}…` : `Posting review for ${name}…`, slow: false });
        if (openRun() !== id) return;
        returnedFrom = id;
        open(listRoute(id));
      };
      const sent = () =>
        setState((s) => {
          s.sending = s.sending.filter((run) => run !== id);
        });
      accepting.set(id, leave);
      try {
        // The buttons the call holds work again once the review left, while it posts.
        const printed = String(await holding(() => call("submit", [id, ...flags]), gone)).trim();
        // A Prompting Time that said nothing of the claim goes back now.
        leave();
        sent();
        sayNotice(owner, { text: approval ? `Approved ${name}.` : `Posted review for ${name}.` });
        return printed;
      } catch (e) {
        accepting.delete(id);
        if (!left) throw e;
        sent();
        setState((s) => {
          s.submitFailure = { run_id: id, message: message(e), flags };
        });
        // The user still on the list the review went back to gets it back as it was, saying why.
        if (state.route === listRoute(id) && route !== null) {
          if (noticeOf === owner) noticeOf = null;
          setState((s) => {
            s.notice = null;
          });
          open(route);
        } else sayNotice(owner, { failed: message(e) });
        throw e;
      }
    },
    /** The Ask panel's new question, and Ask why's on a failed review: about text the user selected,
     * with where it sits, or else about the whole review. Resolves with the saved ask, or the Ask
     * conversation it started. */
    askInPanel: async (question: string, quote: { quote: string; from: string } | null): Promise<Ask | StartedChat> => {
      const id = runId();
      const args = [id, question];
      if (quote) args.push("--quote", quote.quote, "--from", quote.from);
      const saved = await askOrChat(id, [...args, "--json"]);
      if (!("chat" in saved)) void advanceAfter(id, saved.thread);
      return saved;
    },
    /** What AgentChat does to Ask conversation `chat` of the open review (AskChatActions), each a call
     * of whooper ask --chat, after which the review's asks are read again. Rejects with why it refused. */
    chat: (chat: string): AskChatActions => {
      const id = runId();
      const on = async (args: string[]) => {
        await call("ask", [id, "--chat", chat, ...args]);
        if (openRun() === id) await readAsks(id);
      };
      return {
        send: (text) => on([text]),
        steer: (message) => on("text" in message ? ["--steer", message.text] : ["--steer-queued", message.queued]),
        stop: () => on(["--stop"]),
        queueEdit: (item, text) => on(["--queue-edit", item, text]),
        queueRemove: (item) => on(["--queue-remove", item]),
        queueResume: () => on(["--queue-resume"]),
        /** Goes through Prompting Time's confirmation, as an answer to a review's approval does. */
        answer: async (request, reply) => {
          const args = "answers" in reply ? ["answers", ...reply.answers.flatMap((a) => ["--answer", a])] : [reply.option, ...(reply.guidance === undefined ? [] : ["--guide", reply.guidance])];
          const [option, ...rest] = args;
          await act("answer-approval", [id, request, option, "--chat", chat, ...rest]);
          if (openRun() === id) await readAsks(id);
        },
      };
    },
    /** Asks ask `ask` of the open review again, in place, after it was interrupted, stopped, or failed.
     * Resolves with the saved ask. */
    retryAsk: async (ask: number) => {
      const id = runId();
      const thread = shownAsks(id)?.find((a) => a.id === ask)?.thread;
      try {
        return await askInRun(id, [id, "--retry", String(ask), "--json"]);
      } finally {
        if (thread !== undefined) void advanceAfter(id, thread);
      }
    },
    stopAsk,
    startSwarm,
    startCapture,
    startFixes,
    /** One side of a capture's frame of the open review, a screenshot as a data URL or an output's text. */
    captureSide: async (capture: number, frame: number, side: "base" | "head") =>
      (await readCall("show-review", [runId(), "--capture", String(capture), String(frame), side])) as CaptureSide,
    resumeAsk,
    /** Conversation `thread`'s queue in the review shown, or undefined before anything was queued or
     * asked in it this page load. */
    askQueue: (thread: number): AskQueue | undefined => {
      const id = shownRun();
      return id ? state.askQueues[id]?.[thread] : undefined;
    },
    /** Asks `question` as a follow-up in conversation `thread` of the open review: at once when no
     * answer runs and nothing waits in it, else last in its queue. */
    followUp(thread: number, question: string) {
      const id = runId();
      const asks = shownAsks(id) ?? [];
      const queue = queueOf(id, thread);
      const last = lastAsk(asks, thread);
      if (!queue?.queued.length && !queue?.sending && (!last || askStatus(last) !== "asking")) {
        changeQueue(id, thread, (q) => (q.refused = null));
        void askFollowUp(id, thread, queuedAsk(question), asks);
        return;
      }
      changeQueue(id, thread, (q) => (q.queued = [...q.queued, queuedAsk(question)]));
      saveQueue(id, thread);
    },
    /** Replaces queued follow-up `item`'s question in conversation `thread`. */
    editQueued(thread: number, item: number, question: string) {
      const id = runId();
      changeQueue(id, thread, (q) => (q.queued = q.queued.map((i) => (i.id === item ? { ...i, question } : i))));
      saveQueue(id, thread);
    },
    /** Takes queued follow-up `item` out of conversation `thread`'s queue. */
    removeQueued(thread: number, item: number) {
      const id = runId();
      changeQueue(id, thread, (q) => (q.queued = q.queued.filter((i) => i.id !== item)));
      saveQueue(id, thread);
    },
    /** Empties conversation `thread`'s queue. */
    clearQueue(thread: number) {
      const id = runId();
      changeQueue(id, thread, (q) => {
        q.queued = [];
        q.refused = null;
      });
      saveQueue(id, thread);
    },
    /** Holds conversation `thread`'s queue while the user edits a follow-up in it, so the one they edit
     * doesn't go meanwhile. Returns what lets it go, which sends the next if its turn came. */
    holdQueue(thread: number): () => void {
      const id = runId();
      const key = `${id} ${thread}`;
      editingQueue.add(key);
      return () => {
        editingQueue.delete(key);
        advanceShown(id, state.shown?.run_id === id ? state.shown.asks : []);
      };
    },
    /** Asks conversation `thread`'s next queued follow-up after a failure paused the queue. */
    resumeQueue(thread: number) {
      const id = runId();
      changeQueue(id, thread, (q) => (q.refused = null));
      advance(id, thread, shownAsks(id) ?? [], true);
    },
    /** Asks queued follow-up `item` next: first in its queue, then the answer that runs in conversation
     * `thread` stopped, keeping its answer so far and steps as Stop does, or, with none running, at
     * once. Rejects with why the stop failed. */
    async sendQueuedNow(thread: number, item: number) {
      const id = runId();
      changeQueue(id, thread, (q) => {
        const first = q.queued.find((i) => i.id === item);
        if (first) q.queued = [first, ...q.queued.filter((i) => i.id !== item)];
      });
      saveQueue(id, thread);
      const last = lastAsk(shownAsks(id) ?? [], thread);
      // Its stop pauses the queue, as Stop does, so this one is asked as Resume asks it.
      if (last && askStatus(last) === "asking") await stopAsk(last.id);
      advance(id, thread, shownAsks(id) ?? [], true);
    },
    /** Rewrites the open review's places to look in plain words with whooper rewrite-places, which
     * takes the agent a minute or more, so like Ask it holds no button while it runs. The review is read
     * again as its record and overview change, which shows its steps and then the new places; resolves
     * with what it printed, or rejects with why it failed or that it was stopped. */
    rewritePlaces: async () => {
      const id = runId();
      try {
        return printedText(await holdingAsk(() => call("rewrite-places", [id])));
      } finally {
        if (openRun() === id) void readReview(id);
      }
    },
    /** Stops the open review's rewrite of its places, which keeps them as they were. */
    stopRewrite: async () => {
      const id = runId();
      try {
        return printedText(await call("rewrite-places", [id, "--stop"]));
      } finally {
        if (openRun() === id) void readReview(id);
      }
    },
    /** Writes the open review's About this PR with whooper explain, which takes the agent a
     * minute or more, so like Ask it holds no button while it runs. The review is read again as its
     * record and overview change; resolves with what it printed, or rejects with why it failed or
     * that it was stopped. */
    explain: async () => {
      const id = runId();
      try {
        return printedText(await holdingAsk(() => call("explain", [id])));
      } finally {
        if (openRun() === id) void readReview(id);
      }
    },
    /** Stops the open review's whooper explain, which leaves its walkthrough as it was. */
    stopExplain: async () => {
      const id = runId();
      try {
        return printedText(await call("explain", [id, "--stop"]));
      } finally {
        if (openRun() === id) void readReview(id);
      }
    },
    /** Explains `name`, lines start to end of path, a changed function or hunk of the open review, with
     * whooper explain-code, which takes the agent a minute or so, so like Ask it holds no button while it
     * runs; a saved explanation returns at once. The review is read again as its record changes;
     * resolves with what it printed, or rejects with why it failed or that it was stopped. */
    explainCode: async (path: string, name: string, start: number, end: number) => {
      const id = runId();
      try {
        return printedText(await holdingAsk(() => call("explain-code", [id, "--file", path, "--name", name, "--lines", `${start}-${end}`])));
      } finally {
        if (openRun() === id) void readReview(id);
      }
    },
    /** Stops the open review's explanation of `name` in path, which saves none. */
    stopExplainCode: async (path: string, name: string) => {
      const id = runId();
      try {
        return printedText(await call("explain-code", [id, "--file", path, "--name", name, "--stop"]));
      } finally {
        if (openRun() === id) void readReview(id);
      }
    },
    /** Rewrites the places of the runs a list checked, which whooper rewrite-places runs as many at
     * once as reviews run, queuing the rest; holds no button, since it takes minutes, and reads the
     * lists once it ends. Resolves with what it printed for each run or why it could not, in order. */
    rewriteAll: async (ids: readonly string[]): Promise<Outcome[]> => {
      const size = Math.floor(MAX_CALL_ARGS / 2);
      const all: Outcome[] = [];
      try {
        for (let start = 0; start < ids.length; start += size) all.push(...(await holdingAsk(() => actOnCall("rewrite-places", ids.slice(start, start + size), []))));
      } finally {
        readLists();
      }
      return all;
    },
    /** Asks Prompting Time to open url in the user's browser, which it does only for an origin the
     * manifest's page.open_urls lists; rejects with its refusal. */
    openUrl: async (url: string) => {
      await request({ type: "open_url", url });
    },
    /** Asks Prompting Time to open path, an image Whooper saved under runs/, in the Mac's default app
     * for it, such as Preview, which it does only for a folder the manifest's page.open_files lists;
     * rejects with its refusal, or after OPEN_FILE_WAIT_MS without an answer. */
    openFile: async (path: string) => {
      await request(
        { type: "open_file", path },
        { ms: OPEN_FILE_WAIT_MS, message: "Prompting Time didn't answer. It may be older than Whooper's page: quit and reopen Prompting Time after updating it." },
      );
    },
    /** Park, Remove, and Rerun review, whose action keeps its old name, retry, act on the open review. */
    park: (undo = false) => act("park", [runId(), ...(undo ? ["--undo"] : [])]),
    remove: (undo = false) => act("remove", [runId(), ...(undo ? ["--undo"] : [])]),
    retry: () => act("retry", [runId()]),
    /** Stop: stops the open review, which stalled; the next round retries it, as any failed review,
     * until 3 reviews failed at its head. */
    stop: () => act("stop", [runId()]),
    /** Answers approval id that the open review's agent waits on with one of its options; with
     * guidance, the reject-once option, and the agent gets the text as its next message. */
    answerApproval: (id: string, option: string, guidance?: string) =>
      act("answer-approval", [runId(), id, option, ...(guidance === undefined ? [] : ["--guide", guidance])]),
    /** Post review…: posts the review that run `id`'s submit saved once it pushed the fixes and GitHub
     * refused the review (whooper submit --post-only), after Prompting Time's confirmation, then reads
     * the lists and the review again, so its banner goes. */
    postUnposted: (id: string) => actOnUnposted("post-review", id),
    /** I posted it: records that the user posted run `id`'s review on GitHub themselves (whooper submit
     * --posted-by-hand), then reads the lists and the review again; Submit stays locked. */
    markPosted: (id: string) => actOnUnposted("mark-posted", id),
    /** Start now: starts the re-review or follow-up queued for the open review's PR now. */
    startNow: () => act("start-now", [runId()]),
    /** Review anyway: queues a full review of the open review's PR, which the agent declined. */
    reviewAnyway: () => act("review-anyway", [runId()]),
    /** Park, Done, Stop, Remove, Rerun, Review anyway, Start now, or Unqueue for the runs a list
     * checked, or the one its row's ⋯ menu acts on. */
    actOn,
    moveQueued,
    /** Shows the lists' reviews from span on, which reads them again. */
    setSpan: (next: Span) => {
      if (next === span) return;
      span = next;
      setState((s) => {
        s.span = next;
        s.listed = null;
      });
      void readReviews();
    },
    /** The settings whooper-settings get prints, with Whooper's defaults for what config.toml leaves out. */
    readSettings: async () => (await call("get-settings")) as Record<string, unknown>,
    /** Saves changed settings with whooper-settings set, which checks them and rejects with its reason. */
    saveSettings: (changes: Record<string, unknown>) => call("save-settings", [JSON.stringify(changes)]),
    pause: () => act("pause", []),
    resume: () => act("resume", []),
    /** Finds the PRs text names and the rest of their stacks with whooper request, which may run the
     * review agent for a description, so it holds no button. The text follows "--", so text that
     * starts with "-" is still the request. */
    findRequest: async (text: string) => (await call("request", ["--", text])) as RequestResult,
    /** Queues reviews of picks, each owner/repo#n, of the PRs text names, in calls of as many picks as
     * Prompting Time's MAX_CALL_ARGS lets through, one after another, then reads the lists, which then
     * show them as queued. whooper request asks whooper run to start them now, and with rereview, to
     * review each PR again once new commits change its code (--rereview). Resolves with how many
     * it queued, how many of those started at once, whether any waits for a resume or for whooper run,
     * and a line for each pick it could not queue: the PR and whooper request's notes on it, or the
     * call's error. */
    queueRequest: async (
      text: string,
      picks: readonly string[],
      rereview: boolean
    ): Promise<{ queued: number; started: number; paused: boolean; stopped: boolean; refused: string[] }> => {
      const flags = rereview ? ["--queue", "--rereview"] : ["--queue"];
      const size = Math.floor((MAX_CALL_ARGS - 1 - flags.length) / 2);
      let queued = 0;
      let started = 0;
      let paused = false;
      let stopped = false;
      const refused: string[] = [];
      for (let start = 0; start < picks.length; start += size) {
        const part = picks.slice(start, start + size);
        try {
          const printed = (await call("request", [text, ...flags, ...part.flatMap((pick) => ["--pick", pick])])) as RequestResult;
          queued += printed.queued ?? part.length;
          started += printed.started ?? 0;
          for (const pr of printed.prs) {
            if (pr.start === "paused") paused = true;
            if (pr.start === "stopped") stopped = true;
            if (pr.queued === false && part.includes(`${pr.repo}#${pr.pr}`)) refused.push(`${pr.repo}#${pr.pr}: ${pr.notes.join("; ")}`);
          }
        } catch (e) {
          // A call on every pick fails in its own words; one of several says which picks it held.
          refused.push(part.length === picks.length ? message(e) : `${part.join(", ")}: ${message(e)}`);
        }
      }
      await Promise.all([readStatus(), readReviews()]);
      return { queued, started, paused, stopped, refused };
    },
    check,
    /** Runs failed cleanup `id`'s teardown script again (whooper cleanup), then reads the status and
     * the processes, so one that succeeded leaves the Processes tab's Stuck. Rejects with why it
     * failed again. */
    cleanUp: (id: string) => actOnProcesses("cleanup", [id, "--json"]),
    /** Run teardown now: runs the teardown script left pending for checkout folder `folder`, which no
     * process will run (whooper cleanup --pending); one that fails again lists as a failed teardown. */
    runPendingTeardown: (folder: string) => actOnProcesses("cleanup", ["--pending", folder]),
    /** Stop… or Delete sandbox…: stops what the Processes tab lists as `id`, such as review:<run>,
     * ask:<run>/<n>, keeper:<sandbox>, or pid:<pid> (whooper processes --stop); rejects with why
     * Whooper refused, as for a helper that ends on its own or a sandbox still in use. */
    stopProcess: (id: string) => actOnProcesses("processes-act", ["--stop", id]),
    /** Clear all: removes what the Processes tab lists as left behind (whooper processes --clear). */
    clearLeftBehind: () => actOnProcesses("processes-act", ["--clear"]),
    start,
    checkOnceRunning,
    /** How far the round that runs got, as whooper-status says, or null while none runs or for a
     * Whooper from before steps. */
    roundStep: (): RoundStep | null => (state.status?.round.running ? (state.status.round.step ?? null) : null),
    /** Deletes an added comment, the user's or an Ask answer's, from the drafts with whooper draft
     * remove, or discards a candidate the review left out the same way, so its card goes, and says so
     * in `draftsSaid`; resolves with those words. */
    discard: async (finding: string) => {
      const id = runId();
      const comment = state.review ? addedComment(state.review, finding) : undefined;
      const dropped = state.review ? droppedComment(state.review, finding) : undefined;
      const reply = state.review ? threadReplies(state.review).find((r) => r.id === finding) : undefined;
      const drafts = await writeDraft(id, () => ({ op: "remove", finding }));
      if (reply) {
        const said = `Discarded. The reply to ${itemName(reply.comment)} won't post.`;
        setState((s) => {
          if (s.review?.run_id !== id) return;
          s.review.drafts = drafts;
          s.draftsSaid = said;
        });
        return said;
      }
      const what = dropped
        ? `The comment ${TITLE} left out`
        : comment?.origin === "ask"
          ? "The Ask answer"
          : comment?.origin === "place"
            ? "The suggested comment"
            : "Your draft comment";
      const at = comment ?? dropped;
      const said = `Discarded. ${what}${at ? ` on ${at.path.split("/").pop()}${at.line ? `:${at.line}` : ""}` : ""} is out of the review.`;
      setState((s) => {
        if (s.review?.run_id !== id) return;
        s.review.drafts = drafts;
        s.draftsSaid = said;
      });
      return said;
    },
    /** Says what a draft change on run `id` did on the Submit and decision bars, as the Comment box
     * does once it closes; nothing once another review is open. */
    sayDrafts: (id: string, said: string) => {
      setState((s) => {
        if (s.review?.run_id === id) s.draftsSaid = said;
      });
    },
    /** When the page's last check of run `id`'s PR head that read GitHub ended, in ms since the epoch,
     * or null before one. */
    headCheckedAt: (id: string): number | null => headChecked()[id] ?? null,
    checkHead,
    dispose: () => {
      disposed = true;
      window.removeEventListener("focus", onFocus);
      stop();
      stopWatchingTyping();
      clearTimeout(release);
      clearTimeout(gathering);
    },
  };
}
