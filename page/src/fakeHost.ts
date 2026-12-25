import manifest from "../../prompting-time-plugin.json";
import settingsSchema from "../../schemas/settings.json";
import * as fixtures from "./fixtures";
import type { FileDiffMetadata } from "solid-ditto";
import { readPatch, showsLine } from "./patch";
import { CallError, createFakeHost } from "solid-ditto/plugin-page";
import type { Ai } from "solid-ditto/chat";
import {
  fixIncluded,
  type AskChat,
  type AskChoice,
  type AsksShown,
  type BatchResults,
  type Drafts,
  type FileLines,
  type SwarmAngle,
  type SwarmStarted,
  type Capture,
  type ActivityStep,
  type CaptureSide,
  type CaptureStarted,
  type Fixes,
  type FixesStarted,
  type FindingsResult,
  type ListedReview,
  type Overview,
  type CodeExplainRecord,
  type CodeExplanation,
  type PrDetails,
  type Processes,
  type QueuedRequest,
  type QueuedReview,
  type RequestedPr,
  type RequestResult,
  type RoundStep,
  type ListName,
  type PastList,
  type ReviewList,
  type StackReview,
  type MessageEdit,
  type PrComment,
  type PostedMessage,
  type DecisionChange,
  type ReviewDecision,
  type Shown,
  type StuckItem,
  type Submitted,
  type UserStart,
  type StatusReview,
  type StatusWithReviews,
  type WooperStatus,
} from "./protocol";
import { commentLabel, startWords } from "./text";

// A stand-in for Wooper behind Ditto's fake Prompting Time (createFakeHost), for development
// (dev/index.html) and the page's tests. It runs the page's calls of the manifest's actions on the
// invented reviews in fixtures.ts the way Wooper's commands would: drafts change by wooper-draft's
// rules and refusals, a submit builds wooper-submit's request, which Prompting Time's confirmation
// shows, or is refused as wooper-submit refuses a comment outside the diff, an unsafe approval, or
// an @-mention, an ask answers at once, settings save by wooper-settings set's checks and refusals,
// and park, remove, rerun, pause, and resume change what status, reviews, and show-review print,
// after which it says which files changed; given --item for several reviews, they act on each and
// print each one's result, as Wooper does. Ditto's host does what Prompting Time does: it refuses
// an action the manifest does not declare, a call past the argument limits, and a URL or file the
// manifest's page.open_urls or page.open_files doesn't allow, and runs a confirm action's --print
// before the confirmation. It reaches no Wooper, GitHub, or model.

export interface FakeHostOptions {
  /** Prompting Time's confirmation: gets the text it would show for the request wooper-submit
   * --print wrote, and returns whether the user confirmed. Without it every submit is cancelled. A
   * request wooper-submit --print refuses never reaches it. */
  confirmSubmit?: (text: string) => boolean | Promise<boolean>;
  /** Why wooper-submit --with-fixes won't push the fixes at all, as for a fork whose author doesn't
   * let maintainers push to it; then the fixed comments address nothing. Without it the fixes push. */
  wontPush?: string;
  /** Prompting Time's confirmation of an edit of the posted review's message: gets the text it would
   * show for the request wooper review-message edit --print wrote, and returns whether the user
   * confirmed. Without it every edit is cancelled. */
  confirmEdit?: (text: string) => boolean | Promise<boolean>;
  /** Prompting Time's confirmation of a comment on the PR: gets the text it would show for the
   * request wooper review-message comment --print wrote, and returns whether the user confirmed.
   * Without it every comment is cancelled. */
  confirmComment?: (text: string) => boolean | Promise<boolean>;
  /** Prompting Time's confirmation of an answer to an approval a review's agent waits on
   * (answer-approval): gets the text it would show for the request wooper approval --print wrote, and
   * returns whether the user confirmed. Without it every answer is cancelled. */
  confirmApproval?: (text: string) => boolean | Promise<boolean>;
  /** Prompting Time's confirmation of an approval or a withdrawal of one (approve-review,
   * withdraw-approval): gets the text it would show for the request wooper review-decision --print
   * wrote, and returns whether the user confirmed. Without it every change is cancelled. */
  confirmDecision?: (text: string) => boolean | Promise<boolean>;
  /** The PR's head on GitHub, by run, which review-decision reads and an approval approves; without
   * it, the commit the posted review was on. Read at each call, so a test can move it. */
  prHead?: (runId: string) => string;
  /** What GitHub says when it refuses to dismiss an approval, such as "HTTP 403: Must have admin
   * rights to Repository.", after which withdraw-approval requests changes instead; without it
   * GitHub dismisses it. */
  dismissRefused?: string;
  /** GitHub's answer to a confirmed submit, after wooper-submit claimed submit.json, saying posting,
   * which the page hears of as a changed file: resolves once it posted, or rejects with why posting
   * failed, after which the claim is gone as wooper-submit deletes it; without it, it posts at once. */
  post?: (runId: string) => Promise<void> | void;
  /** The route the host opens once the page is ready, as when the user opened a row in Prompting Time. */
  openOnReady?: string;
  /** Whether Prompting Time shows light or dark, which the host says once the page is ready, before the route. */
  theme?: "light" | "dark";
  /** Top-level fields of what show-review prints, by run ID, that replace the fixture's, as a test's
   * variation of a review, such as one without connections. */
  shown?: Record<string, Partial<Shown>>;
  /** What wooper show --capture prints for each side of a capture's frame, by
   * "<run-id>/<capture>/<frame>/<side>"; a side it leaves out has no file. */
  captureSides?: Record<string, CaptureSide>;
  /** The lines of path at run runId's head, which wooper show --file prints from; without it, the
   * patch's lines and invented ones between them. */
  fileLines?: (runId: string, path: string) => string[];
  /** Top-level fields of what status prints that replace the fixture's, as a test's variation of the
   * status, such as one whose rounds_by_day lists no days. Its reviews and items are every review
   * wooper-reviews lists; status, as Wooper's, lists at most 50 items. */
  status?: Partial<StatusWithReviews>;
  /** Parts of what wooper processes prints that replace the fixture's (fixtures.processes); the
   * status's stuck counts its stuck items unless `status` sets it. */
  processes?: Partial<Processes>;
  /** What wooper-settings get prints, in place of the fixture's settings. */
  settings?: Record<string, unknown>;
  /** The runs whose PRs the fake check's sync finds merged, which puts their reviews in Done. */
  syncMerged?: string[];
  /** What wooper check prints once its round started the reviews that may start; "Nothing new to
   * review" without it. */
  checked?: string;
  /** What the page's check of run `runId`'s PR head (sync --run) finds: fields of what show-review
   * prints from then on, such as a since_impact, or null for a check that reads no PR, as for an
   * earlier review. Without it, every check reads no PR. */
  checkHead?: (runId: string) => Partial<Shown> | null;
  /** The error a call of action with args fails with instead of running, as wooper-rerun's when gh
   * can't reach GitHub; null runs it. For park, remove, and rerun it is asked for each run, with the
   * run ID first, as for a call that names one run. */
  refuse?: (action: string, args: string[]) => string | null;
  /** What a call of action with args waits for before it runs, as a slow command keeps the page
   * waiting; undefined runs it at once. */
  wait?: (action: string, args: string[]) => Promise<void> | undefined;
  /** Whether wooper show leaves each review's diff out and lists its files, as for a diff.patch over
   * 256 KiB, so the page reads them with --diff; with partBytes, it cuts each file's diff at line
   * ends into parts of at most that many bytes, as Wooper does a file's over 1 MiB. */
  splitDiffs?: boolean | { partBytes: number };
  /** Whether a chat's turn about `text` asks for an approval, "Run make test", before it answers. */
  chatApproval?: (text: string) => boolean;
  /** What wooper explain-code saves for `name` in path; a canned explanation without it. */
  codeExplanation?: (path: string, name: string) => CodeExplanation;
  /** What a chat's agent answers to a message, with the arguments after it; without it, a sentence
   * that names the message. */
  answer?: (question: string, args: string[]) => string;
  /** What wooper request finds for text, in place of the fake's own: the invented stack of
   * fixtures.requestStack for a reference to one of its PRs or a description that says stack or ledger,
   * and the merged fixtures.mergedRequest for #290. */
  request?: (text: string) => RequestedPr[];
  /** Opens a URL the page may open, as Prompting Time hands it to the user's browser; without it the
   * fake host only records it in `opened`. */
  openUrl?: (url: string) => void;
  /** What Prompting Time answers when the page asks it to start wooper-run: null once it runs, else
   * why it did not start it, such as a missing program. Without it, null. */
  start?: () => string | null;
  /** How the fake wooper run starts a review the user queued, which the fake never runs: started,
   * whose row then says it starts, or waits for a slot behind `ahead` others; unless paused, which
   * holds every one. Without it each waits behind none. */
  userStart?: { start: "started" | "waits"; ahead?: number };
  /** The stacks wooper reviews gives with the reviews, every PR of each, those its reviews' saved
   * stacks know beyond the list's; without it, none. */
  stacks?: ReviewList["stacks"];
}

/** The angles wooper swarm's agents take, in order (src/swarm.rs). */
const SWARM_ANGLES: SwarmAngle[] = [
  { angle: "inputs", title: "Edge-case inputs" },
  { angle: "failures", title: "Failure paths" },
  { angle: "concurrency", title: "Concurrency and ordering" },
  { angle: "callers", title: "Callers and stored data" },
  { angle: "trust", title: "Trust boundaries" },
  { angle: "tests", title: "The PR's own tests" },
];

/** The state folder whose files the fake wooper show names, as ~/.local/state/wooper. */
export const FAKE_STATE = "/fake-home/.local/state/wooper";

/** The extension Wooper saves an image type with, as src/description.rs names its files. */
const EXTENSIONS: Record<string, string> = { "image/png": "png", "image/jpeg": "jpg", "image/gif": "gif", "image/webp": "webp", "image/avif": "avif", "image/svg+xml": "svg" };

/** The groups whose reviews wait on the user, which wooper-reviews lists however old. */
const NEEDS_YOU = new Set(manifest.status.groups.filter((group) => group.needs_you).map((group) => group.id));

/** Status format 2 lists at most this many items. */
const STATUS_ITEMS = 50;

/** Wooper's comment marker and the message of an approval left without one (lib/wooper.py). */
const VETTED = "AI comment (vetted)";
const PRE_APPROVAL = "Pre-approving to unblock";
/** Stands in for wooper-submit's @-mention rule (mentions in src/submit.rs), close enough for the
 * fixtures: it skips no code and takes every handle for a user or team that exists. The page itself
 * never looks for mentions. */
const MENTION = /(?<![\w.@/])@[A-Za-z0-9][A-Za-z0-9-]*(?:\/[A-Za-z0-9_-]+)?/g;
const LABELS: Record<string, string> = {
  caller_visible_bug: "**issue:**",
  ci_failure: "**issue:**",
  nit: "**nit:**",
  question: "**question:**",
  evidence: "**evidence:**",
  other: "**suggestion:**",
  dropped: "**suggestion:**",
};

/** The candidates the review left out that the user hasn't discarded (droppedComments in store.ts). */
const dropped = (result: FindingsResult, choices: Drafts | undefined) => (result.dropped ?? []).filter((d) => !choices?.discarded?.includes(d.id));

/** A follow-up's thread replies that the user hasn't discarded (threadReplies in store.ts). */
const replies = (result: FindingsResult, choices: Drafts | undefined) => (result.thread_replies ?? []).filter((r) => !choices?.discarded?.includes(r.id));

/** What argues against approving a run, as run_concerns in src/submit.rs lists it: with the drafts, each
 * candidate the review left out, and each comment carried from a finding of the previous review, that
 * they include whose text isn't a nit; but the comments in fixed, whose fixes submit --with-fixes pushes. */
function concerns(result: FindingsResult, choices?: Drafts, fixed: string[] = []): string[] {
  const lines: string[] = [];
  if (result.status === "skipped") lines.push(`the review was skipped: ${result.skip_reason}`);
  if (result.approval.verdict !== "approve_once_ci_passes")
    lines.push(`the run's verdict is ${result.approval.verdict}: ${result.approval.reason}`);
  for (const f of result.findings) if (f.kind !== "nit" && !fixed.includes(f.id)) lines.push(`finding ${f.id} is a ${f.kind}: ${f.title}`);
  for (const d of dropped(result, choices)) {
    const choice = choices?.findings[d.id];
    const label = choice?.included ? (commentLabel(choice.text ?? d.body) ?? "suggestion") : "nit";
    if (label !== "nit") lines.push(`left-out comment ${d.id}, which you included, is a ${label}: ${d.title} (${d.path}${d.line ? `:${d.line}` : ""})`);
  }
  for (const r of replies(result, choices)) {
    const choice = choices?.findings[r.id] ?? { included: true };
    const label = choice.included ? (commentLabel(choice.text ?? r.body) ?? "issue") : "nit";
    if (label !== "nit") lines.push(`thread reply ${r.id}, which you included, is a ${label}: ${r.title} (${r.path}:${r.line})`);
  }
  for (const c of choices?.comments ?? []) {
    const choice = choices?.findings[c.id];
    if (c.origin !== "finding" || !choice?.included) continue;
    const label = commentLabel(choice.text ?? c.text) ?? LABELS[c.kind ?? "other"].slice(2, -3);
    if (label !== "nit") lines.push(`carried comment ${c.id}, which you included, is a ${label}: ${c.title ?? ""} (${c.path}${c.line ? `:${c.line}` : ""})`);
  }
  return lines;
}

/** The drafts wooper-draft prints before any change (read_drafts in src/submit.rs): every finding on a
 * line of the diff included, as an approval for a safe run and a comment for any other. */
function firstDrafts(result: FindingsResult): Drafts {
  const findings = Object.fromEntries([...result.findings.filter((f) => f.in_diff), ...(result.thread_replies ?? [])].map((f) => [f.id, { included: true }]));
  return { event: concerns(result).length > 0 ? "COMMENT" : "APPROVE", message: "", findings };
}

interface SchemaNode {
  type?: string;
  properties?: Record<string, SchemaNode>;
  enum?: unknown[];
  items?: SchemaNode;
  minimum?: number;
  exclusiveMinimum?: number;
}

/** check_schema in lib/wooper.py, for the keywords schemas/settings.json uses: the first place value
 * breaks node, in its words. */
function schemaProblem(value: unknown, node: SchemaNode, where: string): string | null {
  const types: Record<string, (v: unknown) => boolean> = {
    object: (v) => typeof v === "object" && v !== null && !Array.isArray(v),
    array: Array.isArray,
    string: (v) => typeof v === "string",
    integer: Number.isInteger,
    number: (v) => typeof v === "number",
  };
  if (node.type && !types[node.type](value)) return `${where} is not of type ${node.type}`;
  if (node.enum && !node.enum.includes(value)) return `${where} is ${JSON.stringify(value)}, not one of ${JSON.stringify(node.enum)}`;
  if (node.minimum !== undefined && typeof value === "number" && value < node.minimum) return `${where} is below ${node.minimum}`;
  if (node.exclusiveMinimum !== undefined && typeof value === "number" && value <= node.exclusiveMinimum) return `${where} is not above ${node.exclusiveMinimum}`;
  if (node.properties && types.object(value)) {
    const extra = Object.keys(value as object).filter((key) => !(key in node.properties!));
    if (extra.length > 0) return `${where} has unexpected ${extra.sort().join(", ")}`;
    for (const [key, sub] of Object.entries(node.properties)) {
      const found = key in (value as object) ? schemaProblem((value as Record<string, unknown>)[key], sub, `${where}.${key}`) : null;
      if (found) return found;
    }
  }
  if (node.items && Array.isArray(value))
    for (const [i, item] of value.entries()) {
      const found = schemaProblem(item, node.items, `${where}[${i}]`);
      if (found) return found;
    }
  return null;
}

/** write_settings in lib/wooper.py: the settings with the given JSON's merged in, or its refusal:
 * values that break the schema, or a schedule wooper-run could not follow. */
function saveSettings(current: Record<string, unknown>, json: string): Record<string, unknown> {
  let values: unknown;
  try {
    values = JSON.parse(json);
  } catch (e) {
    throw new Error(`wooper-settings: the values are not JSON: ${(e as Error).message}`);
  }
  const problem = schemaProblem(values, settingsSchema as SchemaNode, "settings");
  if (problem) throw new Error(`wooper-settings: ${problem}`);
  const merge = (table: Record<string, unknown>, changes: Record<string, unknown>) => {
    for (const [key, value] of Object.entries(changes))
      if (typeof value === "object" && value !== null && !Array.isArray(value)) merge((table[key] ??= {}) as Record<string, unknown>, value as Record<string, unknown>);
      else table[key] = value;
  };
  const merged = structuredClone(current);
  merge(merged, values as Record<string, unknown>);
  const schedule = merged.schedule as { start: string; end: string; days: string[] };
  const minutes = (time: string) => (/^\d{1,2}:\d{1,2}$/.test(time) ? Number(time.split(":")[0]) * 60 + Number(time.split(":")[1]) : NaN);
  if (Number.isNaN(minutes(schedule.start)) || Number.isNaN(minutes(schedule.end)))
    throw new Error('wooper: [schedule] start and end take a 24-hour time such as "18:00"; see config.toml');
  if (schedule.days.length === 0 || minutes(schedule.start) >= minutes(schedule.end))
    throw new Error("wooper: [schedule] needs at least one day and an end after its start; see config.toml");
  return merged;
}

/** Prompting Time's confirmation of each confirm action, from the options, given what its --print printed. */
const CONFIRMS: Record<string, "confirmSubmit" | "confirmEdit" | "confirmComment" | "confirmDecision" | "confirmApproval"> = {
  submit: "confirmSubmit",
  "post-review": "confirmSubmit",
  "edit-review-message": "confirmEdit",
  "comment-on-pr": "confirmComment",
  "approve-review": "confirmDecision",
  "withdraw-approval": "confirmDecision",
  "answer-approval": "confirmApproval",
};


/** How many of a chat's newest items wooper show sends, as eevee-chat's WINDOW_DEFAULT. */
const WINDOW_DEFAULT = 80;
/** The chat with only a window of its items, as eevee-chat's read_window gives it: the newest `limit`,
 * or the newest `limit` before seq `before`. */
function windowed(chat: AskChat, limit: number, before?: number): AskChat {
  const items = chat.chat.items;
  const end = Math.min(before ?? items.length, items.length);
  const first = Math.max(0, end - limit);
  const { first_message: _, ...rest } = chat;
  const firstUser = items[0]?.kind === "user" ? items[0].text : undefined;
  return {
    ...rest,
    ...((chat.kind ?? "ask") === "ask" && first > 0 && firstUser !== undefined ? { first_message: firstUser } : {}),
    chat: { ...chat.chat, items: items.slice(first, end), first_seq: first, has_older: first > 0, has_newer: end < items.length, total: items.length },
  };
}
export function createFakeWooper(options: FakeHostOptions = {}) {
  // A test's findings and drafts stand for the run's own, which drafts and submits read too.
  const records = new Map(
    fixtures.reviewRecords().map((record) => {
      const { findings, drafts } = options.shown?.[record.run_id] ?? {};
      return [record.run_id, { ...record, ...(findings ? { findings } : {}), ...(drafts ? { drafts } : {}) }];
    }),
  );
  const drafts = new Map<string, Drafts>();
  /** The steps of a running review that stepReview wrote. */
  const activities = new Map<string, ActivityStep[]>();
  /** Each run's captures since wooper capture started one, which replace those options.shown gives. */
  const captures = new Map<string, Capture[]>();
  /** Each run's fixes since wooper fixes started a job, which replace those options.shown gives. */
  const fixes = new Map<string, Fixes>();
  // wooper explain-code's records by run, oldest first.
  const codeExplains = new Map<string, CodeExplainRecord[]>();
  /** Each run's Ask conversations on eevee-chat, which wooper ask starts. */
  const chats = new Map<string, AskChat[]>();
  function chatsOf(runId: string): AskChat[] {
    if (!chats.has(runId)) chats.set(runId, structuredClone(options.shown?.[runId]?.chats ?? []));
    return chats.get(runId)!;
  }
  /** What each run's next new Ask conversation starts with, once ask-choose chose it. */
  const nextChoices = new Map<string, AskChoice>();
  const nextChoiceOf = (runId: string): AskChoice => nextChoices.get(runId) ?? options.shown?.[runId]?.next_choice ?? { ai: "claude", model: fixtures.ASK_MODELS.claude, effort: "medium" };
  /** The runs wooper stop stopped. */
  const stopped = new Set<string>();
  const submitted = new Map<string, string>();
  /** The event and message each submit posted, by run. */
  const postedRequests = new Map<string, { event: "APPROVE" | "COMMENT"; body: string }>();
  /** submit.json of each run whose submit pushed the fixes and failed to post the review, once
   * wooper submit --post-only posted it or --posted-by-hand recorded that the user did, by run. */
  const unpostedEnded = new Map<string, Submitted>();
  /** GitHub's copy of each posted review's message, once the fake read or changed it, by run. */
  const github = new Map<string, string>();
  /** submit.json's message_edits, by run. */
  const messageEdits = new Map<string, MessageEdit[]>();
  /** submit.json's added_comments, by run. */
  const addedComments = new Map<string, PrComment[]>();
  /** submit.json's decision_changes, by run. */
  const decisionChanges = new Map<string, DecisionChange[]>();
  /** The runs whose submit claimed submit.json and posts. */
  const posting = new Set<string>();
  // The reviews the status starts with parked, done, or removed stay so until the page undoes it. As
  // Wooper's intent.json, a park and a mark as done hold the PR, owner/repo#12, whichever of its runs
  // was named; the fake marks a removal on the run.
  const start = { ...fixtures.status(), ...options.status }.reviews;
  const prOf = (review: { repo: string | null; pr: number | null }) => `${review.repo}#${review.pr}`;
  /** The PRs the page parked (wooper park). */
  const parked = new Set(start.filter((review) => review.hold === "parked").map(prOf));
  /** The PRs the page marked done (wooper done), which the fake holds at every head. */
  const done = new Set(start.filter((review) => review.hold === "done").map(prOf));
  const removed = new Set(start.filter((review) => review.removed_by_user).map((review) => review.run_id));
  /** The runs whose PRs the fake check's sync found merged. */
  const merged = new Set<string>();
  /** When the page reran each run, whose review the fake never starts, so the rerun stays queued, and
   * whether Review anyway queued it as a full review. */
  const reruns = new Map<string, { at: string; forced: boolean }>();
  /** The runs whose queued re-review or follow-up (next_review) the page started with Start now or a
   * sync, which the fake never runs, so each stays queued, starting as userStart says. */
  const startsAsked = new Set<string>();
  /** What the page's Refresh read of each run's PR, which replaces the fixture's pr_details. */
  const readDetails = new Map<string, PrDetails>();
  let lastSync: WooperStatus["sync"] | undefined;
  /** What each run's check of its PR head found, which show-review prints from then on. */
  const headFound = new Map<string, Partial<Shown>>();
  let paused = false;
  /** The reviews wooper request queued, by owner/repo#n, which the fake never starts. */
  const requested = new Map<string, Omit<QueuedRequest, "start" | "ahead" | "words" | "group" | "actions">>();
  /** The step of the round the page's check started, while it runs, as wooper-status gives it. */
  let roundStep: RoundStep | null = null;

  /** How the fake wooper run starts a review the user queued now (userStart), as status words it. */
  const userStart = (): { start: UserStart; ahead: number } => {
    if (paused) return { start: "paused", ahead: 0 };
    const how = options.userStart ?? { start: "waits" };
    return how.start === "started" ? { start: "starting", ahead: 0 } : { start: "waits", ahead: how.ahead ?? 0 };
  };
  /** What wooper rerun or wooper request prints of how a review it queued starts. */
  const startedLine = () => {
    const { start, ahead } = userStart();
    if (start === "starting") return { word: "started" as const, tail: "" };
    if (start === "paused") return { word: "paused" as const, tail: "; Wooper is paused, and wooper resume starts it" };
    return { word: "waits" as const, tail: `; it starts when a review finishes${ahead > 0 ? ` (${ahead} ahead)` : ""}`, ahead };
  };

  /** What wooper request prints for text, and with --queue queues each --pick, or each selected PR. */
  function request(args: string[]): RequestResult {
    // The text may follow "--", as the page's Find sends it.
    const text = (args[0] === "--" ? args[1] : args[0]) ?? "";
    const queue = args.includes("--queue");
    const picks = args.flatMap((arg, i) => (args[i - 1] === "--pick" ? [arg] : []));
    const refs = [...text.matchAll(/#(\d+)/g)].map((m) => Number(m[1]));
    const own = (): RequestedPr[] => {
      if (refs.includes(290)) return [fixtures.mergedRequest()];
      const stack = fixtures.requestStack();
      if (refs.length > 0) {
        if (refs.some((pr) => stack.some((p) => p.pr === pr))) return stack;
        throw new Error(`wooper-request: found no pull requests for “${text}”: example-org/widgets#${refs[0]}: GitHub has no such pull request`);
      }
      if (/stack|ledger/i.test(text)) return stack;
      throw new Error(`wooper-request: the agent found no pull requests for “${text}”: none: no open pull request fits`);
    };
    const prs = options.request?.(text) ?? own();
    const ref = (pr: RequestedPr) => `${pr.repo}#${pr.pr}`;
    let queued = 0;
    let started = 0;
    const refused: string[] = [];
    for (const pr of prs) {
      if (requested.has(ref(pr))) {
        pr.notes = [...pr.notes, "already queued"];
        pr.selected = false;
      }
      if (!queue) continue;
      const chosen = picks.length > 0 ? picks.includes(ref(pr)) : pr.selected;
      // A pick it can't queue says why, and the others queue, as Wooper's do.
      if (chosen && !pr.queueable) refused.push(`${ref(pr)} can't be queued: ${pr.notes.join("; ")}`);
      pr.queued = chosen && pr.queueable;
      if (!pr.queued) continue;
      queued += 1;
      const how = startedLine();
      pr.start = how.word;
      pr.ahead = how.ahead ?? null;
      if (how.word === "started") started += 1;
      requested.set(ref(pr), {
        repo: pr.repo,
        pr: pr.pr,
        title: pr.title,
        author: pr.author,
        additions: pr.additions ?? null,
        deletions: pr.deletions ?? null,
        changed_files: pr.changed_files ?? null,
        url: pr.url,
        head_sha: pr.head_sha,
        queued_at: "2031-07-27T15:41:00-07:00",
        runs_now: false,
        stack: null,
        stack_words: pr.stack.size > 1 ? `${pr.stack.position} of ${pr.stack.size} in stack` : null,
      });
    }
    // As wooper-reviews finds them, the queued PRs of one request that link by branch are a stack
    // among the list's PRs; the fake takes those it queues now, bottom first, as one.
    const chain = prs.filter((pr) => pr.queued);
    if (chain.length > 1) {
      chain.forEach((pr, i) => {
        requested.get(ref(pr))!.stack = {
          id: ref(chain[0]),
          position: i + 1,
          size: chain.length,
          parent: i === 0 ? null : ref(chain[i - 1]),
          children: i === chain.length - 1 ? [] : [ref(chain[i + 1])],
          bottom_base_ref: chain[0].base_ref,
        };
      });
    }
    if (queue && queued === 0 && refused.length > 0) throw new Error(`wooper-request: ${refused.join("; ")}`);
    if (queue) changed(prs.filter((pr) => pr.queued).map((pr) => `rechecks/${pr.repo.replace("/", "-")}-${pr.pr}.json`));
    const resolved = refs.length > 0 ? "refs" : "agent";
    return { format: 1, text: text.trim(), resolved_by: resolved, prs, notes: refused, ...(queue ? { queued, started } : {}) };
  }
  let settings = options.settings ?? fixtures.settings();
  /** The exit code of each submit wooper-submit --print refused, in order. */
  const refusals: number[] = [];
  /** How many of the page's calls run now, and the most that ran at once. */
  let inFlight = 0;
  let mostInFlight = 0;
  /** Every URL the host opened for the page, in order. */
  const opened: string[] = [];
  /** Every file the host opened for the page, in order. */
  const openedFiles: string[] = [];

  const link = createFakeHost({
    title: manifest.title,
    actions: Object.fromEntries(
      manifest.actions.map(({ name }) => [
        name,
        async (args: string[]) => {
          mostInFlight = Math.max(mostInFlight, ++inFlight);
          try {
            return await run(name, args);
          } finally {
            inFlight -= 1;
          }
        },
      ]),
    ),
    confirmActions: manifest.actions.filter((action) => action.confirm).map((action) => action.name),
    preview: (action, args) => run(action, args, true),
    confirm: (action, _args, printed) => options[CONFIRMS[action]]?.(printed as string) ?? false,
    theme: options.theme,
    openOnReady: options.openOnReady,
    openUrls: manifest.page.open_urls,
    openFiles: manifest.page.open_files.map((folder) => `${FAKE_STATE}/${folder}`),
    openUrl: (url) => {
      opened.push(url);
      options.openUrl?.(url);
    },
    openFile: (path) => void openedFiles.push(path),
    start: () => {
      const refusal = options.start?.() ?? null;
      if (refusal !== null) throw new Error(refusal);
    },
  });
  const post = link.send;

  function record(runId: string, command = "wooper-show") {
    const found = records.get(runId);
    if (!found) throw new Error(`${command}: no run ${runId} in the state folder's runs`);
    return found;
  }

  /** What park, remove, and rerun read of a run: its record, or for a review a test's status lists
   * without one, what the status says of it. */
  function runOf(runId: string, command: string): { repo: string; pr: number; head_sha: string; outcome: Shown["outcome"] } {
    const found = records.get(runId);
    if (found) return found;
    const listed = { ...fixtures.status(), ...options.status }.reviews.find((review) => review.run_id === runId);
    if (!listed?.repo || listed.pr === null) return record(runId, command);
    return { repo: listed.repo, pr: listed.pr, head_sha: listed.head_sha ?? "", outcome: listed.outcome };
  }

  function findingsOf(runId: string, command: string): FindingsResult {
    const findings = record(runId, command).findings;
    if (!findings) throw new Error(`${command}: ${runId} has no findings.json, so its review did not finish`);
    return findings;
  }

  function draftsOf(runId: string, command = "wooper-draft"): Drafts {
    if (!drafts.has(runId)) drafts.set(runId, structuredClone(record(runId, command).drafts ?? firstDrafts(findingsOf(runId, command))));
    return drafts.get(runId)!;
  }

  /** The failed cleanups wooper cleanup ran again, which succeeded. */
  const cleaned = new Set<string>();
  /** The checkout folders whose pending teardown script wooper cleanup --pending ran. */
  const tornDown = new Set<string>();
  /** The processes wooper processes --stop stopped, by their IDs in the list. */
  const stoppedProcesses = new Set<string>();
  /** Whether wooper processes --clear removed what was left behind. */
  let leftCleared = false;

  /** What bin/wooper status prints, with the user's marks and submissions since: no reviews, which
   * wooper reviews and show --versions give, and the reviews a cause holds back in cause_reviews. */
  function status(): WooperStatus {
    const { reviews, ...all } = marked();
    const seen = new Set<string>();
    // As wooper status's cause_reviews: each PR's, or local branch's, newest review that waits or
    // failed at a cause, unless the user removed, posted, parked, or marked it done.
    const atCause = reviews.filter((review) => {
      const key = review.local ? `${review.repo} ${review.local.path} ${review.local.branch}` : `${review.repo}#${review.pr}`;
      if (seen.has(key)) return false;
      seen.add(key);
      return !review.removed_by_user && review.submitted === null && review.hold === null && (review.outcome === "waiting" || review.outcome === "failed") && review.cause !== null;
    });
    return {
      ...all,
      cause_reviews: atCause,
      stuck: options.status?.stuck ?? processes().stuck.length,
      items: all.items.slice(0, STATUS_ITEMS),
      truncated: all.items.length > STATUS_ITEMS,
    };
  }

  /** What wooper show <run> --versions prints: every review of the run's PR, or of its checkout's
   * branch for local work, newest first, with no stack. */
  function versionsOf(runId: string): { versions: StatusReview[] } {
    const reviews = marked().reviews;
    const open = reviews.find((review) => review.run_id === runId);
    if (!open) return { versions: [] };
    const same = (review: StatusReview) =>
      review.repo === open.repo && (open.local ? review.local?.path === open.local.path && review.local?.branch === open.local.branch : !review.local && review.pr === open.pr);
    return { versions: reviews.filter(same).map((review) => ({ ...review, stack: null })) };
  }

  /** What bin/wooper processes --json prints, without what the page's buttons ended since: the failed
   * cleanups wooper cleanup ran again, the pending ones it ran, the unposted reviews posted or marked
   * posted, the processes stopped, with the stalled reviews among them, and what --clear removed. */
  function processes(): Processes {
    const listed: Processes = { ...fixtures.processes(), ...structuredClone(options.processes) };
    const ended = (item: StuckItem) => {
      switch (item.kind) {
        case "failed_teardown":
          return !!item.cleanup && cleaned.has(item.cleanup.id);
        case "pending_teardown":
          return tornDown.has(item.id.slice("pending:".length));
        case "unposted":
          return !!item.run_id && unpostedEnded.has(item.run_id);
        case "stalled":
          return stoppedProcesses.has(`review:${item.run_id}`);
      }
    };
    return {
      stuck: listed.stuck.filter((item) => !ended(item)),
      running: listed.running.filter((item) => !stoppedProcesses.has(item.id)),
      left_behind: leftCleared ? [] : listed.left_behind,
    };
  }

  /** wooper processes --stop <id> and --clear: stops what the list shows as id, a stalled review's
   * review:<run> among them, refusing a process that ends on its own, and removes what was left behind. */
  function actOnProcesses(args: string[]): string {
    const listed = processes();
    if (args[0] === "--clear" && args.length === 1) {
      const removed = listed.left_behind.length;
      leftCleared = true;
      changed(["locks"]);
      return `removed ${removed} ${removed === 1 ? "item" : "items"} left behind\n`;
    }
    const [flag, id] = args;
    if (flag !== "--stop" || !id || args.length !== 2) throw new CallError("wooper-processes: usage: wooper processes --stop <id> | --clear", { exit_code: 1 });
    const stalled = listed.stuck.some((item) => item.kind === "stalled" && `review:${item.run_id}` === id);
    const item = listed.running.find((running) => running.id === id);
    if (!item && !stalled) throw new CallError(`wooper-processes: nothing that runs now is ${id}`, { exit_code: 1 });
    if (item && ["run", "round", "host", "reaper", "teardown_watcher"].includes(item.kind))
      throw new CallError(`wooper-processes: ${item.title} ends on its own`, { exit_code: 1 });
    stoppedProcesses.add(id);
    changed(["locks"]);
    return item?.kind === "keeper" ? `deleted the sandbox ${id.slice("keeper:".length)}\n` : `stopped ${item?.title ?? id}\n`;
  }

  /** What bin/wooper reviews prints: each PR's newest review, when it started since --since, always
   * without it, or when its item waits on the user. */
  /** What wooper reviews prints: the Reviews tab's rows, or with --past a page of the reviews the user
   * removed, each list's stacks, and the newest review of each of their PRs the rows leave out, with
   * the list that holds it. */
  function reviewList(args: string[]): ReviewList | PastList {
    const flag = (name: string) => (args.includes(name) ? args[args.indexOf(name) + 1] : undefined);
    const since = flag("--since") ?? null;
    const all = marked();
    const items = new Map(all.items.map((item) => [item.id, item]));
    const prs = new Set<string>();
    // Each PR's newest review, with the list that holds it, as wooper reviews decides it.
    const newest = all.reviews.flatMap((review) => {
      const pr = `${review.repo}#${review.pr}`;
      // As wooper reviews lists local work: one review per checkout and branch, not per PR.
      const key = review.local ? `${review.repo} ${review.local.path} ${review.local.branch}` : pr;
      if (prs.has(key)) return [];
      prs.add(key);
      const item = items.get(review.run_id) ?? null;
      const inSpan = since === null || Date.parse(review.started_at) >= Date.parse(since);
      const list: ListName | null = item === null ? (inSpan ? "past" : null) : inSpan || NEEDS_YOU.has(item.group) ? "reviews" : null;
      return [{ review: { ...review, item }, pr, list }];
    });
    const stackReviews = (list: ListName, shown: ListedReview[]) => {
      const inStacks = new Set(Object.values(options.stacks?.[list] ?? {}).flatMap((stack) => stack.prs.map((p) => `${p.repo}#${p.pr}`)));
      return newest.filter((e) => inStacks.has(e.pr) && !e.review.local && !shown.some((r) => r.run_id === e.review.run_id)).map((e): StackReview => ({ ...e.review, stack: null, list: e.list }));
    };
    if (args.includes("--past")) {
      // As wooper reviews --past pages the removed reviews that match, newest first.
      const query = flag("--query") ?? "";
      const words = query.toLowerCase().split(/\s+/).filter(Boolean);
      const found = newest
        .filter((e) => e.list === "past")
        .map((e) => e.review)
        .filter((r) => {
          const text = [r.title, r.repo, `${(r.repo ?? "").split("/").pop()}#${r.pr}`, r.author ? `@${r.author}` : null, r.local?.branch, r.local?.path].filter(Boolean).join(" ").toLowerCase();
          return words.every((word) => text.includes(word));
        })
        .sort((a, b) => (a.run_id < b.run_id ? 1 : -1));
      const cursor = flag("--cursor");
      const after = found.filter((r) => cursor === undefined || r.run_id < cursor);
      const limit = Number(flag("--limit") ?? 50);
      const page = after.slice(0, limit);
      return {
        since,
        query,
        reviews: page,
        next_cursor: after.length > limit ? page.at(-1)!.run_id : null,
        total: found.length,
        ...(options.stacks ? { stacks: { past: options.stacks.past ?? {} }, stack_reviews: stackReviews("past", page) } : {}),
      };
    }
    const reviews = newest.filter((e) => e.list === "reviews").map((e) => e.review);
    return {
      since,
      // As wooper reviews lists them: a parked one in Parked, which reruns it or unparks it.
      requests: [...requested.values()].map((r) => {
        const { start, ahead } = userStart();
        if (parked.has(prOf(r))) return { ...r, runs_now: false, start, ahead, words: "parked", group: "parked" as const, actions: ["rerun"] };
        return { ...r, runs_now: roundStep !== null, start, ahead, words: startWords("Review", start, ahead), group: "reviewing" as const, actions: ["park", "unqueue"] };
      }),
      queued: all.queued ?? [],
      reviews,
      removed: newest.filter((e) => e.list === "past").length,
      ...(options.stacks ? { stacks: { reviews: options.stacks.reviews ?? {} }, stack_reviews: stackReviews("reviews", reviews) } : {}),
    };
  }

  /** The status with the user's marks and submissions since, its items all of them. */
  function marked(): StatusWithReviews {
    const base: StatusWithReviews = { ...fixtures.status(), ...structuredClone(options.status) };
    if (base.cleanups) base.cleanups = base.cleanups.filter((c) => !cleaned.has(c.id));
    for (const review of base.reviews) {
      review.hold = parked.has(prOf(review)) ? "parked" : done.has(prOf(review)) ? "done" : null;
      if (merged.has(review.run_id)) review.pr_state = "merged";
      review.removed_by_user = removed.has(review.run_id);
      if (submitted.has(review.run_id)) review.submitted = { event: decisionChanges.get(review.run_id)?.at(-1)?.to ?? draftsOf(review.run_id).event, at: "2031-07-27T15:40:00-07:00" };
      const ended = unpostedEnded.get(review.run_id);
      if (ended) review.submitted = { event: ended.request?.event ?? "COMMENT", at: "2031-07-27T15:40:00-07:00" };
      if (review.hold || review.removed_by_user || review.submitted || merged.has(review.run_id)) review.needs_you = false;
      // A review wooper stop stopped fails, as stopped by the user, with no progress.
      if (stopped.has(review.run_id)) {
        review.outcome = "failed";
        review.progress = null;
        review.cause = { id: "stopped_by_user", summary: "You stopped the review", scope: "pr" };
      }
      // The fake runs no review, so a rerun stays queued, starting as userStart says. A park after it
      // holds it back.
      const rerun = review.hold ? undefined : reruns.get(review.run_id);
      review.rerun_queued_at = rerun?.at ?? null;
      review.rerun_forced = rerun?.forced ?? false;
      review.rerun_runs_now = false;
      const how = rerun ? userStart() : null;
      review.rerun_start = how?.start ?? null;
      review.rerun_ahead = how?.ahead ?? null;
      review.rerun_words = how ? startWords(rerun!.forced ? "Full review" : "Rerun", how.start, how.ahead) : null;
      if (rerun) review.needs_you = false;
      // A queued re-review or follow-up the page started words how it starts, as a rerun does.
      if (review.next_review && startsAsked.has(review.run_id)) {
        const { start, ahead } = userStart();
        review.next_review = { ...review.next_review, start, ahead, starts_at: null, words: startWords(review.next_review.kind, start, ahead), can_start: false };
      }
    }
    // A queued review the page started words how it starts, as Reader::queue does: "follow-up
    // starting…", or "follow-up · 1 ahead".
    // As select does, a parked PR's review waits for no round.
    base.queued = base.queued?.filter((queued) => !parked.has(prOf(queued))).map((queued) => {
      if (!queued.run_id || !startsAsked.has(queued.run_id)) return queued;
      const { start, ahead } = userStart();
      const words = startWords(queued.kind, start, ahead).replace(`${queued.kind} queued · `, `${queued.kind} · `);
      return { ...queued, start, ahead, starts_at: null, words, can_start: false };
    });
    // In status format 2, a removed review leaves the items, a parked one is parked, and a submitted
    // one or a merged PR's is done, each with no dot, and a parked one can't be parked again.
    base.items = base.items.filter((item) => !removed.has(item.id));
    // As review_item words it, a queued rerun moves its review to Reviewing, and its line keeps the
    // repo's name and the author but says the rerun in place of what the review said.
    for (const item of base.items) {
      const review = base.reviews.find((r) => r.run_id === item.id);
      if (!review?.rerun_queued_at) continue;
      item.group = "reviewing";
      item.dot = review.rerun_start === "starting" ? "running" : "idle";
      item.updated_at = review.rerun_queued_at;
      item.actions = item.actions?.map((action) => (action === "review-anyway" ? "rerun" : action));
      const named = (item.detail ?? "").split(" · ").filter((part, i) => i === 0 || part === `@${review.author}`);
      item.detail = [...named, review.rerun_words].join(" · ");
    }
    // As review_item words it, a queued re-review's line ends with how it starts, and Start now leaves
    // the row's actions once it was asked.
    for (const item of base.items) {
      const review = base.reviews.find((r) => r.run_id === item.id);
      const before = options.status?.reviews?.find((r) => r.run_id === item.id)?.next_review;
      if (!review?.next_review || !before || !startsAsked.has(item.id)) continue;
      item.detail = (item.detail ?? "").replace(before.words, review.next_review.words);
      item.actions = item.actions?.filter((action) => action !== "start-now");
    }
    for (const item of base.items) {
      const review = base.reviews.find((r) => r.run_id === item.id);
      const hold = review?.hold;
      const standing = hold === "parked" ? "parked" : merged.has(item.id) ? "merged" : submitted.has(item.id) ? "submitted" : hold === "done" ? "done" : null;
      if (!standing) continue;
      item.group = standing === "parked" ? "parked" : "done";
      item.dot = "idle";
      if (standing === "parked") item.actions = item.actions?.filter((action) => action !== "park");
      if (standing === "submitted") item.actions = item.actions?.filter((action) => action !== "park");
      if (standing === "done" || standing === "submitted") item.actions = item.actions?.filter((action) => action !== "done");
      // As review_item words it, a parked review and a merged PR's say so in place of the standing.
      if (standing !== "submitted" && standing !== "done" && item.detail) item.detail = [...item.detail.split(" · ").slice(0, -1), standing].join(" · ");
    }
    if (lastSync) base.sync = lastSync;
    if (roundStep) base.round = { ...base.round, running: true, step: roundStep };
    // As status_v2 in lib/wooper.py words it, a cause that stops every review outranks a pause.
    base.paused = paused;
    if (paused && !base.blocked) base.agent = { words: "Paused", dot: "idle" };
    return base;
  }

  /** What bin/wooper-show <run-id> prints, with the edits of the posted message in its submitted; a
   * review that ended well without its steps, which only --activity reads. */
  function show(runId: string): Shown {
    const shown = shownAsSaved(runId);
    if (shown.chats) shown.chats = shown.chats.map((chat) => windowed(chat, WINDOW_DEFAULT));
    if (shown.outcome === "reviewed" || shown.outcome === "not_reviewed") {
      delete shown.activity;
      delete shown.setup_tail;
    }
    if (messageEdits.has(runId) && shown.submitted) shown.submitted = { ...shown.submitted, message_edits: structuredClone(messageEdits.get(runId)!) };
    if (addedComments.has(runId) && shown.submitted) shown.submitted = { ...shown.submitted, added_comments: structuredClone(addedComments.get(runId)!) };
    if (decisionChanges.has(runId) && shown.submitted)
      shown.submitted = { ...shown.submitted, decision_changes: [...(shown.submitted.decision_changes ?? []), ...structuredClone(decisionChanges.get(runId)!)] };
    if (options.splitDiffs && shown.diff?.startsWith("diff --git ")) {
      // As wooper show lists a big diff's files, each by its part's number.
      shown.diff_files = diffParts(shown.diff).map(({ text, file }, index) => {
        const path = /^\+\+\+ b\/(.+)$/m.exec(file)?.[1] ?? /^--- a\/(.+)$/m.exec(file)?.[1] ?? null;
        const old = /^--- a\/(.+)$/m.exec(file)?.[1] ?? null;
        return { index, path, old_path: old, bytes: text.length, additions: 0, deletions: 0 };
      });
      shown.diff_stamp = "fake stamp";
      shown.diff = null;
    }
    return shown;
  }

  /** The parts of a patch, as wooper show splits it: each file's, from its diff --git line to the next
   * one's, cut at line ends into parts of at most splitDiffs' partBytes, each with its file's. */
  function diffParts(patch: string): { text: string; file: string }[] {
    const starts = [0, ...[...patch.matchAll(/\ndiff --git /g)].map((found) => found.index + 1)];
    const max = typeof options.splitDiffs === "object" ? options.splitDiffs.partBytes : Infinity;
    return starts.flatMap((start, n) => {
      const file = patch.slice(start, starts[n + 1] ?? patch.length);
      const parts: { text: string; file: string }[] = [];
      let rest = file;
      while (rest.length > max) {
        const end = rest.lastIndexOf("\n", max - 1) + 1 || max;
        parts.push({ text: rest.slice(0, end), file });
        rest = rest.slice(end);
      }
      return [...parts, { text: rest, file }];
    });
  }

  function shownAsSaved(runId: string): Shown {
    const r = record(runId);
    return {
      run_id: runId,
      run: { repo: r.repo, pr: r.pr, head_sha: r.head_sha },
      title: r.title,
      author: r.author,
      outcome: r.outcome,
      findings: structuredClone(r.findings),
      safe_to_approve: r.outcome === "reviewed" && r.findings !== null && concerns(r.findings, draftsOf(runId)).length === 0,
      drafts: r.findings ? structuredClone(draftsOf(runId)) : null,
      diff: r.patch,
      failure: r.failure,
      failure_log: null,
      submitted: submitted.has(runId)
        ? { status: "posted", request: postedRequests.get(runId), response: { id: 1, html_url: `https://github.com/${r.repo}/pull/${r.pr}#pullrequestreview-1` } }
        : posting.has(runId)
          ? { status: "posting" }
          : null,
      cause: r.cause,
      head_sha: r.head_sha,
      hold: parked.has(prOf(r)) ? "parked" : null,
      removed_by_user: removed.has(runId),
      nothing_to_review: null,
      diff_files: null,
      chats: [],
      next_choice: { ai: "claude", model: fixtures.ASK_MODELS.claude, effort: "medium" },
      ask_models: structuredClone(fixtures.ASK_MODELS),
      captures: [],
      fixes: { jobs: [], comments: {} },
      own_pr: false,
      unposted: null,
      overview: null,
      overview_problems: [],
      overview_dropped: null,
      dropped_problems: [],
      commits_since_review: null,
      since_impact: null,
      co_change: [],
      connections: null,
      test_gaps: null,
      examples: null,
      places_patch: null,
      code_explains: [],
      description: null,
      description_html: null,
      // As the review read them as it started; a test's null makes the page read them on its own.
      pr_details: { fetched_at: "2031-07-27T09:00:00-07:00", head_sha: r.head_sha, labels: [], base_ref: "main", head_ref: null, reviewers: [], requested_reviewers: [], checks: { state: null, total: 0, items: [] } },
      stack: null,
      follow_up: null,
      sessions: null,
      ...structuredClone(r.extras),
      ...structuredClone(options.shown?.[runId]),
      ...(chats.has(runId) ? { chats: structuredClone(chats.get(runId)!) } : {}),
      ...(nextChoices.has(runId) ? { next_choice: structuredClone(nextChoices.get(runId)!) } : {}),
      ...(activities.has(runId) ? { activity: structuredClone(activities.get(runId)!) } : {}),
      ...(captures.has(runId) ? { captures: structuredClone(captures.get(runId)!) } : {}),
      ...fixesShown(runId),
      ...(codeExplains.has(runId) ? { code_explains: structuredClone(codeExplains.get(runId)!) } : {}),
      ...(readDetails.has(runId) ? { pr_details: structuredClone(readDetails.get(runId)!) } : {}),
      ...structuredClone(headFound.get(runId)),
      ...(unpostedEnded.has(runId) ? { unposted: null, submitted: structuredClone(unpostedEnded.get(runId)!) } : {}),
    };
  }

  /** wooper show <run-id> --file <path> --side head --lines <first>-<last>: lines of a file the
   * run's patch changes, at its head: options.fileLines's, or else the patch's own lines in its hunks
   * and an invented line between them, to 40 lines past the last hunk, with wooper show's refusals. */
  function fileLines(runId: string, rest: string[]): FileLines {
    const [, path, , side, , range] = rest;
    const shown = show(runId);
    const file = readPatch(shown.diff ?? "").files.find((f) => f.path === path);
    if (!file || side !== "head") throw new CallError(`wooper-show: ${path} is not a file the review's diff changes, at its ${side}`);
    const [start, end] = (range ?? "").split("-").map(Number);
    if (!(start >= 1 && end >= start)) throw new CallError(`wooper-show: --lines takes <first>-<last>, such as 40-59, not ${range}`);
    const all = options.fileLines?.(runId, path) ?? inventedLines(file.diff);
    return { path, side: "head", commit: shown.head_sha ?? "", start, end: Math.max(Math.min(end, all.length), start - 1), total: all.length, lines: all.slice(start - 1, end) };
  }

  /** wooper draft's check of a place's ID for add --from-place and dismiss: a place of the run's
   * overview with a suggested comment. */
  function suggestingPlace(runId: string, id: string) {
    if (!show(runId).overview?.places.some((p) => p.id === id && p.suggested_comment))
      throw new Error(`wooper-draft: the run's overview has no place ${id} with a suggested comment`);
  }

  /** change_drafts in lib/wooper.py: one change, with its refusals; no change prints the drafts. */
  function draft(runId: string, op?: string, ...rest: string[]): Drafts {
    const current = draftsOf(runId);
    if (op === undefined) return structuredClone(current);
    if (submitted.has(runId)) throw new Error(`wooper-draft: ${runId} was already submitted; see its submit.json`);
    if (op === "include" || op === "leave-out" || op === "include-fix" || op === "leave-out-fix" || op === "text") {
      const [finding, text] = rest;
      if (op === "text" && !text?.trim()) throw new Error("wooper-draft: the text is empty; to drop the comment, leave the finding out");
      const result = findingsOf(runId, "wooper-draft");
      const ids = [
        ...result.findings.map((f) => f.id),
        ...dropped(result, current).map((d) => d.id),
        ...replies(result, current).map((r) => r.id),
        ...(current.comments ?? []).map((c) => c.id),
      ];
      if (!ids.includes(finding)) throw new Error(`wooper-draft: the run has no finding ${finding}; its findings are ${ids.join(", ") || "none"}`);
      const choice = (current.findings[finding] ??= { included: false });
      if (op === "text") choice.text = text;
      else if (op.endsWith("-fix")) choice.fix_included = op === "include-fix";
      else choice.included = op === "include";
    } else if (op === "remove") {
      const [id] = rest;
      const result = findingsOf(runId, "wooper-draft");
      if ([...dropped(result, current), ...replies(result, current)].some((d) => d.id === id)) {
        (current.discarded ??= []).push(id);
        delete current.findings[id];
        changed([`runs/${runId}/drafts.json`]);
        return structuredClone(current);
      }
      if (findingsOf(runId, "wooper-draft").findings.some((f) => f.id === id))
        throw new Error(`wooper-draft: ${id} is Wooper's finding, which stays in the review's record; leave it out with wooper draft <run-id> leave-out ${id}`);
      const at = (current.comments ?? []).findIndex((c) => c.id === id);
      if (at < 0) throw new Error(`wooper-draft: the run has no added comment ${id}`);
      current.comments!.splice(at, 1);
      delete current.findings[id];
    } else if (op === "dismiss") {
      const [place] = rest;
      suggestingPlace(runId, place);
      if (!(current.dismissed ??= []).includes(place)) current.dismissed.push(place);
    } else if (op === "add") {
      const chatFlag = rest.indexOf("--from-chat");
      const fromChat = chatFlag >= 0 ? rest.splice(chatFlag, 2)[1] : undefined;
      if (fromChat !== undefined && !chatsOf(runId).some((c) => c.id === fromChat))
        throw new Error(`wooper-draft: the run has no Ask conversation ${fromChat}; --from-chat takes the id of one of its chats`);
      const placeFlag = rest.indexOf("--from-place");
      const fromPlace = placeFlag >= 0 ? rest.splice(placeFlag, 2)[1] : undefined;
      if (fromPlace !== undefined) suggestingPlace(runId, fromPlace);
      const [path, side, line, text] = rest;
      const file = readPatch(record(runId).patch ?? "").files.find((f) => f.path === path);
      if (side !== "LEFT" && side !== "RIGHT") throw new Error(`wooper-draft: the side is ${side}, not LEFT (a deleted line) or RIGHT`);
      if (!text?.trim()) throw new Error("wooper-draft: the comment's text is empty");
      const at = { id: "", path, line: Number(line), side, in_diff: true, title: "", draft: "", kind: "comment" } as const;
      if (!file || !showsLine(file, at))
        throw new Error(`wooper-draft: ${path}:${line} (${side}) is outside the PR's diff, where GitHub takes no comment; make the point in the review's message`);
      const result = findingsOf(runId, "wooper-draft");
      const taken = new Set([...result.findings.map((f) => f.id), ...(result.dropped ?? []).map((d) => d.id), ...(current.comments ?? []).map((c) => c.id)]);
      let k = 1;
      while (taken.has(`you-${k}`)) k++;
      const id = `you-${k}`;
      const origin = fromChat
        ? { origin: "ask" as const, chat: fromChat }
        : fromPlace
          ? { origin: "place" as const, place: fromPlace }
          : { origin: "user" as const };
      (current.comments ??= []).push({ id, path, line: Number(line), side, text, ...origin });
      current.findings[id] = { included: true };
    } else if (op === "message") current.message = rest[0] ?? "";
    else if (op === "approve" || op === "comment") current.event = op === "approve" ? "APPROVE" : "COMMENT";
    else throw new Error(`wooper-draft: unknown change ${op}`);
    changed([`runs/${runId}/drafts.json`]);
    return structuredClone(current);
  }

  /** wooper-submit --print's request, and the text Prompting Time's confirmation would show for it,
   * or its refusal of an included comment on a line outside the PR's diff (exit 14), and without the
   * flag that allows it, of an approval of a run that is not safe to approve (exit 11) or of an
   * @-mention (exit 12), which it checks in that order. */
  function submitRequest(
    runId: string,
    flags: string[],
  ): { text: string; request: { event: "APPROVE" | "COMMENT"; body: string } } | { refused: 11 | 12 | 14; stderr: string } {
    if (submitted.has(runId) || posting.has(runId)) throw new Error(`wooper-submit: ${runId} was already submitted; see its submit.json`);
    const { repo, pr } = record(runId, "wooper-submit");
    const findings = findingsOf(runId, "wooper-submit");
    const choices = draftsOf(runId);
    // The findings, then the candidates the review left out, as draft comments of kind dropped.
    const candidates = dropped(findings, choices).map((d) => ({ ...d, line: d.line ?? 0, draft: d.body, kind: "dropped" as const }));
    // With --with-fixes, the comments whose fixes it pushes, as fixes::included picks them.
    const shownFixes = fixesShown(runId).fixes?.comments ?? {};
    const fixed = flags.includes("--with-fixes")
      ? Object.entries(shownFixes)
          .filter(([id, f]) => f.status === "fixed" && f.patch && f.included && choices.findings[id]?.included)
          .map(([id]) => id)
      : [];
    if (flags.includes("--with-fixes") && fixed.length === 0) throw new Error("wooper-submit: nothing pushed or posted: --with-fixes, but the drafts include no fix");
    const included = [...findings.findings, ...candidates].filter((f) => choices.findings[f.id]?.included && !fixed.includes(f.id));
    // A carried comment whose line is gone is on no line of the diff.
    const lost = (choices.comments ?? [])
      .filter((c) => c.line === null && choices.findings[c.id]?.included)
      .map((c) => ({ id: c.id, path: c.path, line: 0, title: c.title ?? "Your comment" }));
    const outside = [...included.filter((f) => !f.in_diff), ...lost];
    if (outside.length > 0)
      return {
        refused: 14,
        stderr: `wooper-submit: nothing posted: these included comments are on lines outside the PR's diff, where GitHub takes no comment, so it would refuse the whole review:\n${outside.map((f) => `  finding ${f.id}: ${f.title} (${f.path}${f.line ? `:${f.line}` : ""})\n`).join("")}Leave them out with bin/wooper-draft, or make their point in the review's message.\n`,
      };
    const comments = included.map((f) => {
      const text = (choices.findings[f.id].text ?? f.draft).trim();
      const body = /^\*\*[A-Za-z]+(?: \([^)]*\))?:\*\*/.test(text) ? text : `${LABELS[f.kind]} ${text}`;
      return { path: f.path, line: f.line, side: f.side, body: `${VETTED}\n\n${body}` };
    });
    // The added comments come after, as written: an Ask answer's or a suggested comment's with the
    // marker, since an AI wrote it, and the user's own, or one without an origin, with none. One carried
    // from a finding of the previous review posts as that finding would.
    for (const c of choices.comments ?? [])
      if (choices.findings[c.id]?.included && c.line !== null) {
        const text = (choices.findings[c.id].text ?? c.text).trim();
        const labeled = /^\*\*[A-Za-z]+(?: \([^)]*\))?:\*\*/.test(text) ? text : `${LABELS[c.kind ?? "other"]} ${text}`;
        const body = c.origin === "finding" ? `${VETTED}\n\n${labeled}` : c.origin === "ask" || c.origin === "place" ? `${VETTED}\n\n${text}` : text;
        comments.push({ path: c.path, line: c.line, side: c.side, body });
      }
    const threadReplies = replies(findings, choices)
      .filter((r) => choices.findings[r.id]?.included)
      .map((r) => {
        const text = (choices.findings[r.id].text ?? r.body).trim();
        const labeled = /^\*\*[A-Za-z]+(?: \([^)]*\))?:\*\*/.test(text) ? text : `**issue:** ${text}`;
        // The reply to the review message posts as a comment in the PR's conversation, quoting it.
        if (r.quote !== undefined) {
          const quoted = r.quote.trimEnd().split("\n").map((line) => `> ${line}`.trimEnd()).join("\n");
          return { issue_comment: true, body: `${VETTED}\n\n${quoted}\n\n${labeled}` };
        }
        return { comment_id: r.github_id, body: `${VETTED}\n\n${labeled}` };
      });
    if (comments.length === 0 && fixed.length === 0 && threadReplies.length === 0 && choices.event === "COMMENT" && !choices.message.trim())
      throw new Error(
        "wooper-submit: nothing to submit: the drafts include no comment, have no message, and do not approve; change them with bin/wooper-draft",
      );
    const message =
      choices.event === "APPROVE" && !choices.message.trim() ? (comments.length > 0 ? PRE_APPROVAL : "") : choices.message;
    const unsafe = concerns(findings, choices, options.wontPush ? [] : fixed);
    if (choices.event === "APPROVE" && unsafe.length > 0 && !flags.includes("--approve-anyway"))
      return {
        refused: 11,
        stderr: `wooper-submit: nothing posted: the review approves the PR, and Wooper judges it not safe to approve:\n${unsafe.map((c) => `  ${c}\n`).join("")}On the review's page in Prompting Time, close this and press Approve anyway or Post as comment. From a terminal, pass --approve-anyway, or make the review a comment with bin/wooper draft <run-id> comment.\n`,
      };
    const places: [string, string][] = [...comments.map((c): [string, string] => [`in the comment on ${c.path}:${c.line}`, c.body]), ["in the message", message]];
    const mentioned = places.flatMap(([where, text]) => (text.match(MENTION) ?? []).map((handle) => `  ${handle} ${where}\n`));
    if (mentioned.length > 0 && !flags.includes("--allow-mentions"))
      return {
        refused: 12,
        stderr: `wooper-submit: nothing posted: posting would notify these people or teams on GitHub:\n${mentioned.join("")}If one isn't a person or team, such as a package name or a path, write it in backticks, like \`${mentioned[0].trim().split(" ")[0]}\`, and GitHub notifies no one. To notify them, close this and press Post anyway on the review's page in Prompting Time. From a terminal, pass --allow-mentions.\n`,
      };
    const request = {
      commit_id: "0123456789abcdef0123456789abcdef01234567",
      event: choices.event,
      body: message,
      comments,
      ...(threadReplies.length > 0 ? { replies: threadReplies } : {}),
      ...(fixed.length > 0 ? { fixes: { repo, branch: `pr-${pr}`, commits: fixed.map((comment) => ({ comment })) } } : {}),
    };
    const count = `${fixed.length} fix commit${fixed.length === 1 ? "" : "s"}`;
    const push = options.wontPush
      ? `won't push the ${count}: ${options.wontPush}; each fix posts with its comment instead, as a suggestion when it can be one`
      : `pushes ${count} to ${repo} branch pr-${pr}, then posts the review at the new head`;
    const pushes = fixed.length > 0 ? [push] : [];
    return { text: [`Submit this review to ${repo}#${pr}?`, ...pushes, JSON.stringify(request, null, 2)].join("\n"), request };
  }

  /** Parks or unparks the PR of a run, or of owner/repo#12, as wooper park does, and prints what it
   * did. It stops a review that runs; the fake has no review to stop. */
  function park(ref: string, ...flags: string[]): string {
    const named = /^([^/#\s]+\/[^/#\s]+)#(\d+)$/.exec(ref);
    const r = named ? { repo: named[1], pr: Number(named[2]) } : runOf(ref, "wooper-park");
    const name = prOf(r);
    const intent = `prs/${r.repo.replace("/", "-")}-${r.pr}/intent.json`;
    if (flags.includes("--undo")) {
      if (!parked.delete(name)) return `${name} is not parked`;
      changed([intent]);
      return `unparked ${name}; the next round reviews it when there is work`;
    }
    if (parked.has(name)) return `${name} is already parked`;
    done.delete(name);
    parked.add(name);
    changed([intent]);
    return `parked ${name}; Wooper starts no review of it until bin/wooper park ${ref} --undo`;
  }

  /** Marks the run's PR done, or unmarks it, as wooper done does, and prints what it did. */
  function markDone(runId: string, ...flags: string[]): string {
    const r = runOf(runId, "wooper-done");
    const name = prOf(r);
    const intent = `prs/${r.repo.replace("/", "-")}-${r.pr}/intent.json`;
    if (flags.includes("--undo")) {
      if (!done.delete(name)) return `${name} is not marked done`;
      changed([intent]);
      return `unmarked ${name} as done; its review is back in the section it had`;
    }
    if (r.outcome === "running") throw new Error("wooper-done: the review is still running; mark it done once it ends");
    parked.delete(name);
    done.add(name);
    changed([intent]);
    return `marked ${name} done; new commits bring a re-review, and bin/wooper done ${runId} --undo unmarks it`;
  }

  /** Marks or unmarks a run as wooper-remove does, and prints what it did. */
  function mark(marks: Set<string>, command: string, word: string, runId: string, ...flags: string[]): string {
    const r = runOf(runId, command);
    if (r.outcome === "running")
      throw new Error(`${command}: the review is still running; ${command.slice(8)} it once it ends`);
    const name = `${runId} (${r.repo}#${r.pr})`;
    if (flags.includes("--undo")) {
      if (!marks.delete(runId)) return `${name} is not marked as ${word}`;
      changed([`runs/${runId}/${word}-by-user`]);
      return `unmarked ${name} as ${word}`;
    }
    if (marks.has(runId)) return `${name} is already marked as ${word}`;
    marks.add(runId);
    changed([`runs/${runId}/${word}-by-user`]);
    return `marked ${name} as ${word}`;
  }

  /** The files a command changed that the page has not heard of yet, null for more than one event
   * lists, or undefined when none wait. */
  let unsaid: string[] | null | undefined;
  function changed(files: string[] | null) {
    // As Prompting Time's watch does, it tells the page after the command that wrote the files ends,
    // in one event for what the command wrote, as the watch's 250 ms debounce gathers a command's writes.
    const first = unsaid === undefined;
    unsaid = unsaid === null || files === null ? null : [...(unsaid ?? []), ...files];
    if (!first) return;
    queueMicrotask(() => {
      const files = unsaid ?? null;
      unsaid = undefined;
      post({ type: "changed", files });
    });
  }

  /** park, remove, or rerun on one run, as a call that names it alone. */
  function actOnRun(action: string, runId: string, flags: string[]): string {
    const refusal = options.refuse?.(action, [runId, ...flags]);
    if (refusal) throw new Error(refusal);
    switch (action) {
      case "park":
        return park(runId, ...flags);
      case "remove":
        return mark(removed, "wooper-remove", "removed", runId, ...flags);
      case "done":
        return markDone(runId, ...flags);
      case "stop":
        stopped.add(runId);
        changed([`runs/${runId}/stopped-by-user`]);
        return `stopped ${runId}; the next round retries it, as any failed review, and bin/wooper park ${runId} holds it back`;
      case "unqueue": {
        // As wooper unqueue: the PR's waiting review, a request or one the queue lists, leaves.
        const queued = options.status?.queued ?? [];
        const listed = queued.some((q) => `${q.repo}#${q.pr}` === runId);
        if (!requested.has(runId) && !listed)
          throw new Error(`wooper-unqueue: ${runId} has no review waiting to start; wooper status lists those under queued`);
        requested.delete(runId);
        if (listed) options.status = { ...options.status, queued: queued.filter((q) => `${q.repo}#${q.pr}` !== runId) };
        changed(["rechecks"]);
        return `took ${runId}'s review off the queue; the next poll, sync, or request may queue it again`;
      }
      case "start-now": {
        const all = marked();
        const review = all.reviews.find((r) => r.run_id === runId);
        const queued = review?.next_review ?? all.queued?.find((q) => q.run_id === runId);
        if (!review || !queued?.can_start) throw new Error(`wooper-start: no review of ${runId}'s PR waits to start`);
        startsAsked.add(runId);
        changed([`start-now/${review.repo!.replace("/", "-")}-${review.pr}.json`]);
        const what = `the ${queued.kind} of ${review.repo}#${review.pr} at ${queued.head_sha}`;
        const how = startedLine();
        return how.word === "started" ? `started ${what}` : `queued ${what}${how.tail}`;
      }
      default: {
        // A request with no review yet, by its PR: a rerun unparks it, and it stays queued.
        const request = requested.get(runId);
        if (request && action === "rerun") {
          const was = parked.delete(runId);
          changed([`rechecks/${request.repo.replace("/", "-")}-${request.pr}.json`]);
          const how = startedLine();
          const what = `another review of ${runId} at ${request.head_sha}`;
          return `${was ? `unparked ${runId}, and ` : ""}${how.word === "started" ? `started ${what}` : `queued ${what}${how.tail}`}`;
        }
        // rerun, and review-anyway, which is wooper rerun --full.
        const r = runOf(runId, "wooper-rerun");
        const forced = action === "review-anyway";
        removed.delete(runId);
        parked.delete(prOf(r));
        done.delete(prOf(r));
        reruns.set(runId, { at: "2031-07-27T15:40:00-07:00", forced });
        changed([`rechecks/${r.repo.replace("/", "-")}-${r.pr}.json`]);
        const what = `${forced ? "a full review" : "another review"} of ${r.repo}#${r.pr} at ${r.head_sha}`;
        const how = startedLine();
        return how.word === "started" ? `started ${what}` : `queued ${what}${how.tail}`;
      }
    }
  }

  /** park, remove, or rerun as Wooper runs them: on the one run ID, printing its line, or on each
   * --item, printing each run's line or refusal. */
  function actOnRuns(action: string, args: string[]): string | BatchResults {
    const items = args.flatMap((arg, i) => (args[i - 1] === "--item" ? [arg] : []));
    const flags = args.filter((arg, i) => arg !== "--item" && args[i - 1] !== "--item");
    if (items.length === 0) return `${actOnRun(action, flags[0], flags.slice(1))}\n`;
    if (items.length === 1) return `${actOnRun(action, items[0], flags)}\n`;
    return {
      format: 1,
      results: [...new Set(items)].map((item) => {
        try {
          return { item, result: actOnRun(action, item, flags) };
        } catch (e) {
          return { item, error: (e as Error).message };
        }
      }),
    };
  }

  const fakeAnswer = (question: string) =>
    `The fake host stands in for wooper-ask here, which would run the review's agent and answer from the review's record, about: ${question}`;
  /** Starts a job's chat in run `runId`, as wooper swarm, capture, and fixes do (ask_chat::start_job):
   * kind, with its angle or capture, and its brief as its first message, whose turn runs as a
   * question's does; returns its id. */
  function startJobChat(runId: string, kind: "swarm" | "capture" | "fixes", brief: string, extra: { angle?: string; capture?: number } = {}): string {
    const id = (chatsOf(runId).length + 1).toString(16).padStart(32, "0");
    const r = record(runId);
    const chat: AskChat = {
      id,
      run_id: runId,
      agent: "claude",
      ai: "claude",
      choice: { ai: "claude" },
      level: "auto",
      place: "mac",
      quote: null,
      from: null,
      finding: null,
      started_at: new Date().toISOString(),
      context: `Wooper review: ${r.repo}#${r.pr}`,
      chat: { format: 1, id, status: "idle", items: [], queue: [], queue_held: false, context: null, first_seq: 0, has_older: false, has_newer: false, total: 0 },
      kind,
      ...extra,
    };
    chatsOf(runId).push(chat);
    startTurn(runId, chat, brief);
    return id;
  }

  async function ask(args: string[]): Promise<unknown> {
    const refusal = options.refuse?.("ask", args);
    if (refusal) throw new Error(refusal);
    const [runId, ...rest] = args;
    const flag = (name: string) => (rest.includes(name) ? rest[rest.indexOf(name) + 1] : undefined);
    const chatId = flag("--chat");
    if (chatId !== undefined) return chatAction(runId, chatId, rest.filter((_, i) => rest[i] !== "--chat" && rest[i - 1] !== "--chat"));
    const id = (chatsOf(runId).length + 1).toString(16).padStart(32, "0");
    const r = record(runId);
    // It starts with the review's next choice (ask-choose), on that choice's AI.
    const choice = nextChoiceOf(runId);
    const chat: AskChat = {
      id,
      run_id: runId,
      agent: choice.ai,
      ai: choice.ai,
      choice: structuredClone(choice),
      level: "auto",
      place: "mac",
      quote: flag("--quote") ?? null,
      from: flag("--from") ?? null,
      finding: null,
      started_at: new Date().toISOString(),
      context: `Wooper review: ${r.repo}#${r.pr}`,
      chat: { format: 1, id, status: "idle", items: [], queue: [], queue_held: false, context: null, first_seq: 0, has_older: false, has_newer: false, total: 0 },
    };
    chatsOf(runId).push(chat);
    startTurn(runId, chat, rest[0]);
    return { chat: id, state: structuredClone(chat.chat) };
  }

  /** wooper ask-choose <run-id> [--chat <id>] <choice-json>: with --chat, the Ask conversation's
   * model, effort, and budget, printed as show --asks lists it; either way what the review's next
   * new conversation starts with, printed as {run_id, next_choice} without --chat. It refuses as
   * Wooper does: a job's chat, a chat from before Wooper recorded its AI, and another AI. */
  function askChoose(args: string[]): unknown {
    const [runId, ...rest] = args;
    const chatId = rest[0] === "--chat" ? rest[1] : undefined;
    const choice = JSON.parse(rest.at(-1)!) as AskChoice;
    if (chatId === undefined) {
      nextChoices.set(runId, choice);
      changed([`runs/${runId}/asks/choice.json`]);
      return { run_id: runId, next_choice: choice };
    }
    const chat = chatsOf(runId).find((c) => c.id === chatId);
    if (!chat) throw new CallError(`wooper ask-choose: review ${runId} has no chat ${chatId}`);
    if ((chat.kind ?? "ask") !== "ask") throw new CallError(`wooper ask-choose: nothing chosen: chat ${chatId} is a job's, which keeps the model its job started with`);
    if (!chat.ai) throw new CallError(`wooper ask-choose: nothing chosen: chat ${chatId} started before Wooper let a conversation choose its model; start a new one to choose`);
    if (choice.ai !== chat.ai) throw new CallError(`wooper ask-choose: chat ${chatId} runs on ${chat.ai}; start a new chat to run ${choice.ai}`);
    chat.choice = choice;
    nextChoices.set(runId, choice);
    changed([`chats/${chat.id}/head.json`, `runs/${runId}/asks/choice.json`]);
    return windowed(chat, WINDOW_DEFAULT);
  }

  let chatItems = 0;
  const chatItem = () => `item-${++chatItems}`;
  /** Runs a turn of chat with text, as wooper run's host would: running until `wait` lets it go,
   * then the agent's answer, or with options.chatApproval, an approval the user answers first. */
  function startTurn(runId: string, chat: AskChat, text: string) {
    const state = chat.chat;
    state.items.push({ kind: "user", id: chatItem(), text, at: Date.now() });
    state.status = "running";
    changed([`chats/${chat.id}/items.jsonl`]);
    const turn = state.items.length;
    void Promise.resolve(options.wait?.("ask", [runId, text])).then(() => {
      // A stop or steer ended this turn meanwhile.
      if (state.status !== "running" || state.items.slice(turn).some((i) => i.kind === "ended")) return;
      if (options.chatApproval?.(text)) {
        state.items.push({ kind: "approval", id: chatItem(), title: "Run make test", detail: null, status: "waiting", answer: null, options: [
          { option_id: "allow", label: "Allow", kind: "allow_once" },
          { option_id: "reject", label: "Reject", kind: "reject_once" },
        ] });
        state.status = "needs_you";
        changed([`chats/${chat.id}/items.jsonl`]);
        return;
      }
      endTurn(runId, chat, options.answer?.(text, []) ?? fakeAnswer(text));
    });
  }

  /** Ends chat's turn with answer, and runs its next queued message unless the queue is held. */
  function endTurn(runId: string, chat: AskChat, answer: string) {
    const state = chat.chat;
    state.items.push({ kind: "assistant", id: chatItem(), text: answer, streaming: false });
    state.items.push({ kind: "ended", id: chatItem(), reason: "completed", error: null });
    state.status = "idle";
    changed([`chats/${chat.id}/items.jsonl`]);
    const next = state.queue_held ? undefined : state.queue.shift();
    if (next) startTurn(runId, chat, next.text);
  }

  let queuedIds = 0;
  /** wooper ask <run-id> --chat <id> ...: what AgentChat does to a chat (src/ask_chat.rs). */
  function chatAction(runId: string, id: string, rest: string[]): string {
    const chat = chatsOf(runId).find((c) => c.id === id);
    if (!chat) throw new Error(`wooper-ask: review ${runId} has no chat ${id}`);
    const state = chat.chat;
    const interrupt = () => {
      state.items.push({ kind: "ended", id: chatItem(), reason: "interrupted", error: null });
      for (const item of state.items) if ((item.kind === "approval" || item.kind === "question") && item.status === "waiting") item.status = "cancelled";
      state.status = "idle";
    };
    const [what, ...more] = rest;
    if (what === "--stop") {
      if (state.status === "idle") throw new Error(`wooper-ask: chat ${id} runs no turn`);
      interrupt();
      state.queue_held = true;
    } else if (what === "--queue-resume") {
      state.queue_held = false;
      const next = state.status === "idle" ? state.queue.shift() : undefined;
      if (next) startTurn(runId, chat, next.text);
    } else if (what === "--queue-edit") state.queue = state.queue.map((q) => (q.id === more[0] ? { ...q, text: more[1] } : q));
    else if (what === "--queue-remove") state.queue = state.queue.filter((q) => q.id !== more[0]);
    else if (what === "--steer" || what === "--steer-queued") {
      const text = what === "--steer" ? more[0] : state.queue.find((q) => q.id === more[0])?.text;
      if (text === undefined) throw new Error(`wooper-ask: chat ${id} has no queued message ${more[0]}`);
      state.queue = state.queue.filter((q) => q.id !== more[0]);
      if (state.status !== "idle") interrupt();
      startTurn(runId, chat, text);
    } else if (what !== undefined && !what.startsWith("--")) {
      if (state.status === "idle" && !state.queue.length) startTurn(runId, chat, what);
      else state.queue.push({ id: `queued-${++queuedIds}`, text: what });
    } else throw new Error("wooper-ask: usage: wooper ask <run-id> --chat <id> ...");
    changed([`chats/${id}/items.jsonl`]);
    return `chat ${id}\n`;
  }

  /** wooper approval <run-id> <request> <option> --chat <id>: answers what a chat's agent asks, once
   * Prompting Time's confirmation showed the chat, its review, and the answer, which print returns;
   * the turn then goes on to its answer. */
  async function answerChat(runId: string, request: string, option: string, id: string, print: boolean): Promise<string> {
    const chat = chatsOf(runId).find((c) => c.id === id);
    const item = chat?.chat.items.find((i) => i.id === request);
    if (!chat || item?.kind !== "approval" || item.status !== "waiting")
      throw new CallError(`wooper approval: chat ${id} of review ${runId} waits on no request ${request}`, { exit_code: 1 });
    const chosen = item.options.find((o) => o.option_id === option);
    if (!chosen) throw new CallError(`wooper approval: request ${request} has no option ${option}`, { exit_code: 1 });
    const shown = { chat: chat.context, agent_asks: item.title, answer: chosen.label };
    if (print) return JSON.stringify(shown, null, 2);
    item.status = "answered";
    item.answer = option;
    chat.chat.status = "running";
    endTurn(runId, chat, options.answer?.(item.title, []) ?? fakeAnswer(item.title));
    return `Answered request ${request} of chat ${id}\n`;
  }

  /** wooper swarm: starts --agents agents, 4 unless it says, each an ask on its angle that answers at
   * once that nothing broke, unless `options.answer` says otherwise; prints what it started (--json). */
  async function swarm(args: string[]): Promise<SwarmStarted> {
    const refusal = options.refuse?.("swarm", args);
    if (refusal) throw new Error(refusal);
    const [runId, ...rest] = args;
    const agents = rest.includes("--agents") ? Number(rest[rest.indexOf("--agents") + 1]) : 4;
    const started: SwarmStarted = { run_id: runId, asks: [] };
    for (const angle of SWARM_ANGLES.slice(0, agents)) {
      const brief = `Swarm mode: try to break this pull request. Your angle: ${angle.title}.`;
      const chat = startJobChat(runId, "swarm", brief, { angle: angle.angle });
      started.asks.push({ chat, ...angle });
    }
    return started;
  }

  /** A run's fixes as wooper show lists them, each fix included as fix_included in src/fixes.rs
   * decides it from the drafts. */
  function fixesShown(runId: string): { fixes?: Fixes } {
    const given = fixes.get(runId) ?? options.shown?.[runId]?.fixes;
    if (!given) return {};
    const shown = structuredClone(given);
    // The drafts, or the first ones of a run with findings, whose comments' inclusion the rule reads.
    const choices = (drafts.get(runId) ?? (options.shown?.[runId]?.findings ? draftsOf(runId) : null))?.findings ?? {};
    for (const [id, fix] of Object.entries(shown.comments)) fix.included = fixIncluded(given.comments, choices, id);
    return { fixes: shown };
  }

  /** wooper fixes: starts the fix agent's chat, labeled Fixes, and a job that says fixing; prints
   * what it started (--json). */
  async function startFixes(args: string[]): Promise<FixesStarted> {
    await options.wait?.("fixes", args);
    const refusal = options.refuse?.("fixes", args);
    if (refusal) throw new CallError(refusal);
    const [runId] = args;
    const before = fixes.get(runId) ?? structuredClone(options.shown?.[runId]?.fixes ?? { jobs: [], comments: {} });
    const id = Math.max(0, ...before.jobs.map((j) => j.id)) + 1;
    const chat = startJobChat(runId, "fixes", "Fixes: make the fix for each review comment below.");
    fixes.set(runId, { ...before, jobs: [...before.jobs, { id, chat, status: "fixing", problem: null }] });
    changed([`runs/${runId}/fixes/${id}`]);
    return { run_id: runId, fixes: id, chat, comments: 1 };
  }

  /** wooper capture: starts a capture agent's chat, which the page names Capture the change, and a capture that says
   * capturing; prints what it started (--json). */
  async function capture(args: string[]): Promise<CaptureStarted> {
    const refusal = options.refuse?.("capture", args);
    if (refusal) throw new CallError(refusal);
    const [runId] = args;
    const before = captures.get(runId) ?? structuredClone(show(runId).captures ?? []);
    const id = Math.max(0, ...before.map((c) => c.id)) + 1;
    const chat = startJobChat(runId, "capture", "Change capture: show what this change does by running it.", { capture: id });
    captures.set(runId, [...before, { id, chat, status: "capturing", summary: null, frames: [], problem: null }]);
    changed([`runs/${runId}/captures/${id}`]);
    return { run_id: runId, capture: id, chat };
  }

  /** wooper explain-code <run-id> --file <path> --name <name> --lines <a>-<b>: prints a saved
   * explanation at once; else says explaining, waits for options.wait, then saves
   * options.codeExplanation's explanation, or a canned one, unless --stop stopped it meanwhile. */
  async function explainCode(args: string[]): Promise<string> {
    const refusal = options.refuse?.("explain-code", args);
    if (refusal) throw new CallError(refusal);
    const runId = args[0];
    const flag = (name: string) => args[args.indexOf(name) + 1];
    const [path, name] = [flag("--file"), flag("--name")];
    const all = codeExplains.get(runId) ?? [];
    const now = all.find((r) => r.path === path && r.name === name);
    const save = (record: CodeExplainRecord) => {
      codeExplains.set(runId, [...(codeExplains.get(runId) ?? []).filter((r) => r !== now && !(r.path === path && r.name === name)), record]);
      changed([`runs/${runId}/code-explain/0123456789abcdef.json`]);
    };
    const head = show(runId).run?.head_sha ?? "";
    if (args.includes("--stop")) {
      const running = (codeExplains.get(runId) ?? []).find((r) => r.path === path && r.name === name);
      if (running?.status !== "explaining") throw new CallError(`wooper-explain-code: the explanation is not running; it is ${running?.status ?? "unknown"}`);
      save({ ...running, status: "stopped", steps: undefined, ended_at: "2031-07-27T15:41:00Z" });
      return "stopped the explanation; nothing was saved";
    }
    if (now?.status === "explained") return `Explained ${name} at ${head.slice(0, 7)} before; this is the saved explanation.`;
    const [start, end] = flag("--lines").split("-").map(Number);
    const base = { path, name, lines: [start, end] as [number, number], head, agent: "claude", started_at: "2031-07-27T15:40:00Z" };
    save({ ...base, status: "explaining", steps: ["Reading github.json"] });
    await options.wait?.("explain-code", args);
    if ((codeExplains.get(runId) ?? []).find((r) => r.path === path && r.name === name)?.status === "stopped") throw new CallError("wooper-explain-code: stopped; no explanation was saved");
    const explanation = options.codeExplanation?.(path, name) ?? {
      does: `Runs \`${name}\` for its caller.`,
      changed: "Retries an upload up to five times.",
      callers: [],
      questions: ["What happens after the fifth try?", "Who sees the error?"],
    };
    save({ ...base, status: "explained", explanation, ended_at: "2031-07-27T15:41:00Z" });
    return `Explained ${name} at ${head.slice(0, 7)}.`;
  }

  /** As wooper check: the round it asks for syncs, fetches, polls, and starts reviews, each step in
   * wooper-status's round.step as it reaches it, after what options.wait waits for with the step as
   * its argument, then prints what it started (options.checked). Its sync puts the merged PRs'
   * reviews in Done, as wooper-sync does. */
  async function check(): Promise<string> {
    const refusal = options.refuse?.("check", []);
    if (refusal) throw new Error(refusal);
    try {
      for (const step of ["sync", "fetch", "poll", "start"] as const) {
        roundStep = step;
        changed(["round.lock/round.json"]);
        await options.wait?.("check", [step]);
        if (step === "sync") sync();
      }
      // As a whole round, it starts every queued re-review and follow-up that may start.
      for (const review of marked().reviews.filter((r) => r.next_review?.can_start)) startsAsked.add(review.run_id);
    } finally {
      roundStep = null;
      changed(null);
    }
    return `${options.checked ?? "Nothing new to review"}\n`;
  }

  /** As the round's sync: finds the merged PRs not found merged yet, which puts their reviews in Done,
   * and saves what it did as the last sync. */
  function sync() {
    const found = (options.syncMerged ?? []).filter((id) => !merged.has(id));
    for (const id of found) merged.add(id);
    const asked = { ...fixtures.status(), ...options.status }.sync?.to_ask ?? 0;
    const now = new Date().toISOString();
    lastSync = {
      last: {
        format: 1,
        started_at: now,
        ended_at: now,
        result: "done",
        message: found.length > 0 ? `${found.length} merged` : `nothing changed; ${asked} open PRs`,
        asked,
        calls: 1,
        counts: { merged: found.length, open: asked - found.length },
        rate_limit: null,
        errors: [],
      },
      to_ask: asked - found.length,
    };
    changed(["sync/last.json"]);
  }

  /** Runs action as Wooper's command does; with print, a confirm action runs as its --print does,
   * up to the request Prompting Time's confirmation shows, which it returns. */
  async function run(action: string, args: string[], print = false): Promise<unknown> {
    if (action === "ask") return ask(args);
    if (action === "swarm") return swarm(args);
    if (action === "capture") return capture(args);
    if (action === "fixes") return startFixes(args);
    if (action === "explain-code") return explainCode(args);
    if (action === "check") return check();
    await options.wait?.(action, args);
    if (action === "park" || action === "done" || action === "stop" || action === "remove" || action === "rerun" || action === "review-anyway" || action === "start-now" || action === "unqueue")
      return actOnRuns(action, args);
    const refusal = options.refuse?.(action, args);
    if (refusal) throw new Error(refusal);
    const [runId, ...rest] = args;
    switch (action) {
      case "status":
        return status();
      case "processes":
        return processes();
      case "processes-act":
        return actOnProcesses(args);
      case "cleanup":
        // As wooper cleanup --pending: it ran the pending script and prints nothing.
        if (runId === "--pending") {
          tornDown.add(rest[0]);
          changed(["cleanups/pending"]);
          return "";
        }
        // As wooper cleanup: the script succeeded, so the failure is forgotten.
        cleaned.add(runId);
        changed([`cleanups/${runId}.json`]);
        return { id: runId, cleaned: true };
      case "reviews":
        return reviewList(args);
      case "show-review":
        if (rest[0] === "--file") return fileLines(runId, rest);
        if (rest[0] === "--capture") {
          const [, n, frame, side] = rest;
          const found = options.captureSides?.[`${runId}/${n}/${frame}/${side}`];
          if (!found) throw new CallError(`wooper-show: capture ${n} has no ${side} side of frame ${frame}`);
          return structuredClone(found);
        }
        if (rest[0] === "--image") {
          const n = Number(rest[1]);
          const saved = show(runId).description_images?.[n];
          if (!saved || !("type" in saved)) throw new CallError(`wooper-show: the review's description has no saved image ${n}`);
          return { data_url: fixtures.fakeImage(n), path: `${FAKE_STATE}/runs/${runId}/description/${n + 1}.${EXTENSIONS[saved.type] ?? "img"}` };
        }
        if (rest[0] === "--activity") {
          const saved = shownAsSaved(runId);
          return { run_id: runId, activity: saved.activity ?? [], setup_tail: saved.setup_tail ?? null };
        }
        if (rest[0] === "--versions") return versionsOf(runId);
        if (rest[0] === "--diff") {
          // As wooper show --diff 0-3,7 prints those parts of the run's diff.patch.
          const all = diffParts(shownAsSaved(runId).diff ?? "");
          const wanted = rest[1].split(",").flatMap((piece) => {
            const [first, last = first] = piece.split("-").map(Number);
            return Array.from({ length: last - first + 1 }, (_, i) => first + i);
          });
          return { run_id: runId, diff_stamp: "fake stamp", parts: wanted.map((index) => ({ index, text: all[index].text })) };
        }
        if (rest[0] === "--asks") {
          // As wooper show --asks [--chat <id> [--before <seq>]] [--limit <n>]: each chat's newest
          // items, or those before seq of one.
          const flag = (name: string) => (rest.includes(name) ? rest[rest.indexOf(name) + 1] : undefined);
          const only = flag("--chat");
          const all = (shownAsSaved(runId).chats ?? []).filter((chat) => only === undefined || chat.id === only);
          if (only !== undefined && all.length === 0) throw new Error(`wooper-show: run ${runId} has no chat ${only}`);
          const before = flag("--before");
          return {
            run_id: runId,
            chats: all.map((chat) => windowed(chat, Number(flag("--limit") ?? WINDOW_DEFAULT), before === undefined ? undefined : Number(before))),
            next_choice: nextChoiceOf(runId),
            ask_models: shownAsSaved(runId).ask_models,
          } satisfies AsksShown;
        }
        return show(runId);
      case "ask-choices": {
        // As wooper ask-choices [--refresh] <ai>: the AI's models, kept for an hour.
        const ai = args.at(-1) as Ai;
        if (!["claude", "codex", "devin"].includes(ai)) throw new CallError(`wooper ask-choices: ${ai} is not an AI eevee-chat runs`);
        return fixtures.modelChoices(ai);
      }
      case "ask-choose":
        return askChoose(args);
      case "local-follow-up":
        // As wooper review-local-work --from-page: the follow-up started, as its own run.
        return `Reviewing ${record(runId).repo} as run 20310801T000000Z-local; wooper review-local-work --wait waits for the result, and Wooper's page shows it.\n`;
      case "details": {
        // As wooper details reads the PR now: its pending checks have passed since, and a PR read
        // for the first time has no labels, reviewers, or checks.
        const before = show(runId).pr_details;
        const now: PrDetails = before
          ? { ...before, checks: { ...before.checks, items: before.checks.items.map((c) => (c.state === "pending" ? { ...c, state: "passed" as const } : c)) } }
          : { fetched_at: "", head_sha: record(runId).head_sha, labels: [], base_ref: "main", head_ref: null, reviewers: [], requested_reviewers: [], checks: { state: null, total: 0, items: [] } };
        now.fetched_at = new Date().toISOString();
        readDetails.set(runId, now);
        changed([`runs/${runId}/pr-details.json`]);
        return structuredClone(now);
      }
      case "draft":
        return draft(runId, ...rest);
      case "submit": {
        const preview = submitRequest(runId, rest);
        // Prompting Time shows a refusal in its confirmation, which the user can only close, and then
        // tells the page the preview's exit code and stderr.
        if ("refused" in preview) {
          refusals.push(preview.refused);
          throw new CallError(preview.stderr.trim(), { exit_code: preview.refused, stderr: preview.stderr });
        }
        if (print) return preview.text;
        const { repo, pr } = record(runId);
        // wooper-submit claims submit.json before it posts, which Prompting Time's watch reports
        // while it posts.
        posting.add(runId);
        changed([`runs/${runId}/submit.json`]);
        try {
          await options.post?.(runId);
        } catch (e) {
          posting.delete(runId);
          changed([`runs/${runId}/submit.json`]);
          throw new CallError(`wooper-submit: posting failed; unless GitHub answered with an error, check the PR before submitting again:\n${(e as Error).message}`, {
            stage: "run",
            exit_code: 1,
          });
        }
        posting.delete(runId);
        const printed = `posted the review: https://github.com/${repo}/pull/${pr}#pullrequestreview-1`;
        submitted.set(runId, printed);
        postedRequests.set(runId, { event: preview.request.event, body: preview.request.body });
        changed([`runs/${runId}/submit.json`]);
        return `${printed}\n`;
      }
      case "post-review":
      case "mark-posted": {
        // As wooper submit --post-only and --posted-by-hand: each acts only on a submit.json saying
        // posting that holds the pushed fixes, which wooper show gives as unposted.
        const stuck = show(runId).unposted;
        const flag = action === "post-review" ? "--post-only" : "--posted-by-hand";
        if (!stuck)
          throw new CallError(`wooper-submit: ${flag} acts on a submit that did not finish, and ${runId} has none`, {
            stage: "run",
            exit_code: 1,
          });
        const head = (stuck.fixes as { head?: string } | null)?.head ?? "";
        const { repo, pr } = record(runId);
        const drafted = draftsOf(runId);
        // GitHub doesn't let the user approve their own PR, so the review posts as a comment.
        const event = drafted.event === "APPROVE" && show(runId).own_pr ? "COMMENT" : drafted.event;
        const request = { commit_id: head, event, body: drafted.message };
        if (action === "post-review") {
          if (print) return JSON.stringify(request, null, 2);
          const url = `https://github.com/${repo}/pull/${pr}#pullrequestreview-1`;
          unpostedEnded.set(runId, { status: "posted", request, response: { id: 1, html_url: url } });
          changed([`runs/${runId}/submit.json`]);
          return `posted the review: ${url}\n`;
        }
        unpostedEnded.set(runId, { status: "posted", request });
        changed([`runs/${runId}/submit.json`]);
        return `recorded that you posted the review of ${runId} on GitHub yourself; Wooper won't submit it again\n`;
      }
      case "review-message":
        return postedMessage(runId);
      case "edit-review-message": {
        // [run-id, --was, <sha>, <text>], as the page sends them.
        const [, was, text] = rest;
        if (!text.trim())
          throw new CallError("wooper review-message: nothing posted: the new message is empty, and GitHub can't add a message back to a review left without one", { exit_code: 1 });
        const now = postedMessage(runId);
        if (was !== now.was)
          throw new CallError(`wooper review-message: nothing posted: the review's message changed on GitHub since you opened it, so saving would overwrite that change. It now says:\n${now.body}`, {
            exit_code: 13,
            stderr: "",
          });
        if (!now.body.trim())
          throw new CallError(
            `wooper review-message: nothing posted: GitHub can't add a message to a review that was submitted without one. Post the text as a comment on the PR instead: wooper review-message comment ${runId} <text>`,
            { exit_code: 1 },
          );
        const request = { review_id: now.review_id, url: now.url, body: text.trimEnd(), replaces: now.body };
        if (print) return JSON.stringify(request, null, 2);
        github.set(runId, request.body);
        messageEdits.set(runId, [...(messageEdits.get(runId) ?? []), { at: new Date().toISOString(), old: now.body, new: request.body }]);
        changed([`runs/${runId}/submit.json`]);
        return `saved the review's message on GitHub: ${now.url}\n`;
      }
      case "comment-on-pr": {
        // [run-id, <text>], as the page sends them.
        const [text] = rest;
        if (!text.trim()) throw new CallError("wooper review-message comment: nothing posted: the comment is empty", { exit_code: 1 });
        // Refuses, as wooper does, a run with no posted review.
        postedMessage(runId);
        const { repo, pr } = record(runId);
        const request = { repo, pr: String(pr), body: text.trimEnd() };
        if (print) return JSON.stringify(request, null, 2);
        const comments = addedComments.get(runId) ?? [];
        const url = `https://github.com/${request.repo}/pull/${request.pr}#issuecomment-${8800 + comments.length}`;
        addedComments.set(runId, [...comments, { at: new Date().toISOString(), body: request.body, url }]);
        changed([`runs/${runId}/submit.json`]);
        return `posted the comment on the PR: ${url}\n`;
      }
      case "review-decision":
        return reviewDecision(runId);
      case "approve-review":
      case "withdraw-approval": {
        const now = reviewDecision(runId);
        const flag = (name: string) => (rest.includes(name) ? rest[rest.indexOf(name) + 1] : undefined);
        const text = (flag("--message") ?? "").trimEnd();
        const { repo, pr } = record(runId);
        const at = new Date().toISOString();
        const changes = decisionChanges.get(runId) ?? [];
        const posted = 8000 + changes.length;
        const postedUrl = `https://github.com/${repo}/pull/${pr}#pullrequestreview-${posted}`;
        if (action === "approve-review") {
          if (now.decision === "APPROVE")
            throw new CallError("wooper review-decision approve: nothing posted: your review already approves the PR; withdraw takes the approval back", { exit_code: 1 });
          const head = flag("--head");
          if (head && head !== now.pr_head)
            throw new CallError(`wooper review-decision approve: nothing posted: the PR's head moved since you opened it: it is now ${now.pr_head}, not ${head}. Look again at what you approve.`, { exit_code: 13 });
          const request = { repo, pr: String(pr), replaces: now.decision, reviewed_commit: now.reviewed_commit, review: { commit_id: now.pr_head, event: "APPROVE", ...(text ? { body: text } : {}) } };
          if (print) return JSON.stringify(request, null, 2);
          decisionChanges.set(runId, [...changes, { at, from: now.decision, to: "APPROVE", method: "approve", review_id: posted, url: postedUrl, commit_id: now.pr_head, message: text }]);
          changed([`runs/${runId}/submit.json`]);
          return `Approved the PR on GitHub at ${now.pr_head.slice(0, 12)}: ${postedUrl}\n`;
        }
        if (now.decision !== "APPROVE")
          throw new CallError("wooper review-decision withdraw: nothing posted: your review does not approve the PR now, so there is no approval to withdraw", { exit_code: 1 });
        if (!text.trim())
          throw new CallError("wooper review-decision withdraw: nothing posted: GitHub requires a message to dismiss an approval or to request changes", { exit_code: 1 });
        const approval = [...(show(runId).submitted?.decision_changes ?? [])].reverse().find((c) => c.method === "approve");
        const reviewId = approval?.review_id ?? now.review_id;
        const url = approval?.url ?? now.url;
        const request = { repo, pr: String(pr), dismiss: { review_id: reviewId, url, message: text }, if_github_refuses: { commit_id: now.pr_head, event: "REQUEST_CHANGES", body: text } };
        if (print) return JSON.stringify(request, null, 2);
        const refused = options.dismissRefused;
        if (!refused) {
          decisionChanges.set(runId, [...changes, { at, from: "APPROVE", to: "DISMISSED", method: "dismiss", review_id: reviewId, url, commit_id: approval?.commit_id ?? now.reviewed_commit, message: text }]);
          changed([`runs/${runId}/submit.json`]);
          return `Dismissed your approval on GitHub: ${url}\n`;
        }
        decisionChanges.set(runId, [
          ...changes,
          { at, from: "APPROVE", to: "REQUEST_CHANGES", method: "request_changes", review_id: posted, url: postedUrl, commit_id: now.pr_head, message: text, dismiss_refused: refused },
        ]);
        changed([`runs/${runId}/submit.json`]);
        return `GitHub refused to dismiss your approval (${refused}), so Wooper requested changes instead, which replaces the approval: ${postedUrl}\n`;
      }
      case "get-settings":
        return structuredClone(settings);
      case "save-settings":
        settings = saveSettings(settings, runId);
        return "";
      case "request":
        return request(args);
      case "sync": {
        if (runId === "--run") {
          // As wooper sync --run: what it found shows in the review from then on.
          const id = rest[0];
          const found = options.checkHead?.(id) ?? null;
          if (!found) return { run_id: id, checked: false, why: "not the newest review of its PR in the lists", entry: null };
          headFound.set(id, found);
          changed(["sync/last.json"]);
          return { run_id: id, checked: true, why: null, entry: {} };
        }
        throw new Error("The page runs wooper sync only with --run; Check now runs wooper check.");
      }
      case "queue-move": {
        // As wooper queue move: the PR goes before or after another's, or to the top or the bottom,
        // and each round's reviews stay in their round, this round's first, except that a later
        // round's review moved next to one of the running round's joins that round.
        const queue = options.status?.queued ?? [];
        const name = (q: QueuedReview) => `${q.repo}#${q.pr}`;
        const moved = queue.find((q) => name(q) === runId);
        if (!moved) throw new Error(`wooper queue move: ${runId} has no review waiting to start; wooper status lists those under queued`);
        const side = rest[0] === "--before" || rest[0] === "--after" ? rest[0].slice(2) : null;
        const other = side ? queue.find((q) => name(q) === rest[1]) : undefined;
        if (side && !other) throw new Error(`wooper queue move: ${rest[1]} has no review waiting to start, so ${runId} can't go ${side} it`);
        const others = queue.filter((q) => q !== moved);
        const joins = moved.when !== "this-round" && (side ? other?.when === "this-round" : rest[0] === "--top" && others.some((q) => q.when === "this-round"));
        const at = rest[0] === "--top" ? 0 : !other ? others.length : others.indexOf(other) + (side === "after" ? 1 : 0);
        const joined: QueuedReview = { ...moved, when: "this-round", start: "waits", starts_at: null, words: `${moved.kind} · starts next` };
        others.splice(at, 0, joins ? joined : moved);
        const rounds = ["this-round", "next-round"];
        const order = others.map((q, i) => ({ q, i })).sort((a, b) => rounds.indexOf(a.q.when ?? "") - rounds.indexOf(b.q.when ?? "") || a.i - b.i);
        options.status = { ...options.status, queued: order.map(({ q }) => q) };
        changed(["queue-order.json"]);
        return { pr: runId, queued: options.status.queued!.map(name), pulled: joins };
      }
      case "answer-approval": {
        if (rest.includes("--chat")) return answerChat(runId, rest[0], rest[1], rest[rest.indexOf("--chat") + 1], print);
        // As wooper approval: Prompting Time confirms the request --print wrote, and then the review's
        // agent goes on, so the approval leaves its progress.
        const [id, option] = rest;
        const guideAt = rest.indexOf("--guide");
        const guidance = guideAt >= 0 ? rest[guideAt + 1] : undefined;
        const review = { ...fixtures.status(), ...options.status }.reviews.find((r) => r.run_id === runId);
        const approval = review?.progress?.approvals?.find((a) => a.id === id);
        if (!approval) throw new CallError(`wooper approval: nothing answered: no request ${id} waits`, { exit_code: 1 });
        const chosen = approval.options.find((o) => o.option_id === option);
        if (!chosen) throw new CallError(`wooper approval: nothing answered: ${option} isn't one of ${approval.options.map((o) => o.option_id).join(", ")}`, { exit_code: 1 });
        if (guidance !== undefined && !guidance.trim())
          throw new CallError("wooper approval: nothing answered: guidance needs the text the agent gets", { exit_code: 1 });
        if (guidance !== undefined && chosen.kind !== "reject_once")
          throw new CallError(`wooper approval: nothing answered: guidance goes with the option that rejects the call once, and ${option} doesn't`, { exit_code: 1 });
        // eevee-chat's text for a job's answer: the review's run, its context, the request, and the answer.
        const request = {
          job: runId,
          context: `Wooper review: ${review!.repo}#${review!.pr}`,
          request: id,
          agent_asks: approval.title,
          detail: approval.detail,
          answer: chosen.label,
          option_id: option,
          kind: chosen.kind,
          ...(guidance === undefined ? {} : { guidance }),
        };
        if (print) return JSON.stringify(request, null, 2);
        const answered = { ...review!, progress: { ...review!.progress!, approvals: review!.progress!.approvals!.filter((a) => a.id !== id) } };
        options.status = { ...options.status, reviews: options.status!.reviews!.map((r) => (r.run_id === runId ? answered : r)) };
        changed([`runs/${runId}/approvals`]);
        return `Answered ${approval.title}: ${chosen.label}${guidance === undefined ? "" : ", with your guidance"}\n`;
      }
      case "pause":
      case "resume":
        paused = action === "pause";
        changed(["paused"]);
        return "";
      default:
        throw new Error(`the fake host does not run ${action}`);
    }
  }

  /** wooper review-message show: the posted review's message as the fake GitHub has it, which starts
   * as the one submit.json says Wooper last set, or its refusal of a run with no posted review. */
  function postedMessage(runId: string): PostedMessage {
    const submittedNow = show(runId).submitted;
    if (submittedNow?.status !== "posted" || submittedNow.response?.id == null)
      throw new CallError(`wooper review-message: nothing was posted from ${runId}: it has no submit.json; submit the review first`, { stage: "run", exit_code: 1 });
    const posted = submittedNow.message_edits?.at(-1)?.new ?? submittedNow.request?.body ?? "";
    if (!github.has(runId)) github.set(runId, posted);
    const body = github.get(runId)!;
    return {
      run_id: runId,
      review_id: submittedNow.response.id,
      url: submittedNow.response.html_url ?? "",
      event: submittedNow.request?.event ?? "COMMENT",
      state: submittedNow.request?.event === "APPROVE" ? "APPROVED" : "COMMENTED",
      body,
      posted,
      changed_on_github: body.trimEnd() !== posted.trimEnd(),
      // A stand-in for the SHA-256 wooper prints; the page only hands it back.
      was: `sha-of:${body}`,
      edits: structuredClone(submittedNow.message_edits ?? []),
    };
  }

  /** wooper review-decision show: the posted review's decision as submit.json and the changes since
   * have it, and the PR's head as prHead says, or the refusal of a run with no posted review. */
  function reviewDecision(runId: string): ReviewDecision {
    const submittedNow = show(runId).submitted;
    if (submittedNow?.status !== "posted" || submittedNow.response?.id == null)
      throw new CallError(`wooper review-decision: nothing was posted from ${runId}: it has no submit.json; submit the review first`, { stage: "run", exit_code: 1 });
    const changes = submittedNow.decision_changes ?? [];
    const decision = changes.at(-1)?.to ?? submittedNow.request?.event ?? "COMMENT";
    const reviewed = submittedNow.request?.commit_id ?? record(runId).head_sha ?? "";
    const head = options.prHead?.(runId) ?? reviewed;
    return {
      run_id: runId,
      review_id: submittedNow.response.id,
      url: submittedNow.response.html_url ?? "",
      decision,
      offers: decision === "APPROVE" ? "withdraw" : "approve",
      reviewed_commit: reviewed,
      pr_head: head,
      head_moved: head !== reviewed,
      changes: structuredClone(changes),
    };
  }

  return {
    /** The page's link to Ditto's fake Prompting Time, for connectHost. */
    link,
    /** Every message the page sent that fits the protocol, in order. */
    received: link.calls,
    refusals,
    /** Changes the message of run runId's posted review on the fake GitHub, as the user would on
     * github.com, which says nothing to the page. */
    editOnGithub(runId: string, body: string) {
      github.set(runId, body);
    },
    opened,
    openedFiles,
    /** Writes the answer so far of chat `chatId`'s turn in run `runId`, as the chat's host rewrites
     * its items while the agent writes, and says the chat's file changed. */
    streamChat(runId: string, chatId: string, soFar: string) {
      const items = chatsOf(runId).find((c) => c.id === chatId)!.chat.items;
      const last = items.at(-1);
      if (last?.kind === "assistant" && last.streaming) last.text = soFar;
      else items.push({ kind: "assistant", id: chatItem(), text: soFar, streaming: true });
      changed([`chats/${chatId}/items.jsonl`]);
    },
    /** Says files in Wooper's state folder changed, as Prompting Time's watch does when a command
     * the page didn't start writes them, such as a review taking its PR's lock. */
    filesChanged(files: string[]) {
      changed(files);
    },
    /** Writes run `runId`'s steps, as a running review appends to activity.jsonl, and says that file
     * changed. */
    stepReview(runId: string, activity: ActivityStep[]) {
      activities.set(runId, structuredClone(activity));
      changed([`runs/${runId}/activity.jsonl`]);
    },
    /** How many times the page asked Prompting Time to start wooper-run. */
    starts: () => link.calls.filter((m) => m.type === "start").length,
    /** The calls of action the page made, each with its arguments. */
    calls: (action: string) => link.calls.flatMap((m) => (m.type === "call" && m.action === action ? [m.args] : [])),
    /** The page's show-review calls but its reads of the open review's versions (show-review <run>
     * --versions), which it sends beside each read of the lists. */
    reviewCalls: () => link.calls.flatMap((m) => (m.type === "call" && m.action === "show-review" && !m.args.includes("--versions") ? [m.args] : [])),
    /** Opens a route, as when the user opens a row or Command-J in Prompting Time. */
    open: (route: string) => post({ type: "open", route }),
    /** Says files changed, as Prompting Time's watch does, such as after a wooper-show's files changed. */
    changed: (files: string[] | null) => post({ type: "changed", files }),
    /** Replaces top-level fields of what status prints, as Wooper's state changes on its own, such as
     * a queued review that starts, and says round.json changed. */
    setStatus(fields: Partial<StatusWithReviews>) {
      options.status = { ...options.status, ...fields };
      post({ type: "changed", files: ["round.lock/round.json"] });
    },
    /** Switches light or dark, as Prompting Time does when the user switches it. */
    theme: (mode: "light" | "dark") => post({ type: "theme", mode }),
    /** The most of the page's calls that ran at once so far. */
    mostInFlight: () => mostInFlight,
    /**
     * Says files changed as Prompting Time's watch does while reviews of runs run in parallel: every
     * 250 ms, `events` times, the files they wrote since the last, which are each one's transcript
     * and output logs, a few files of the clones it sets up in head/ and base/, and every 4th time
     * its run.json; every 10th event says null, as the watch does when more files changed than one
     * event lists, such as a clone's thousands. Runs on setTimeout, so a test with fake timers
     * advances it; resolves after the last event.
     */
    burst(runs: readonly string[], events = 40): Promise<void> {
      return new Promise((done) => {
        let sent = 0;
        const tick = () => {
          sent += 1;
          const files = runs.flatMap((run) => [
            `runs/${run}/transcript.jsonl`,
            `runs/${run}/stdout.log`,
            `runs/${run}/head/src/file${sent}.go`,
            `runs/${run}/base/src/file${sent}.go`,
            ...(sent % 4 === 0 ? [`runs/${run}/run.json`] : []),
          ]);
          post({ type: "changed", files: sent % 10 === 0 ? null : files });
          if (sent < events) setTimeout(tick, 250);
          else done();
        };
        setTimeout(tick, 250);
      });
    },
    /** Runs one of the manifest's actions as Wooper from a terminal would, past the page, such as a
     * park, which then says which files changed. */
    fromTerminal: (action: string, args: string[]) => run(action, args),
    /** Changes the run's drafts as wooper-draft from a terminal would, and says drafts.json changed. */
    changeFromElsewhere(runId: string, op: string, ...rest: string[]) {
      draft(runId, op, ...rest);
    },
  };
}

/** A head file for a patch file: its hunks' new lines where they are, an invented line elsewhere, and
 * 40 lines after the last hunk, unless it ends fewer than 3 unchanged lines after its last change, at
 * the file's end. */
export function inventedLines(file: FileDiffMetadata): string[] {
  const last = file.hunks.at(-1);
  const tail = last?.hunkContent.at(-1);
  const total = last ? last.additionStart + last.additionCount - 1 + (tail?.type === "context" && tail.lines >= 3 ? 40 : 0) : 0;
  const lines = Array.from({ length: total }, (_, index) => `// line ${index + 1} of ${file.name.split("/").at(-1)}, unchanged`);
  for (const hunk of file.hunks) {
    let line = hunk.additionStart;
    for (const part of hunk.hunkContent) {
      const count = part.type === "context" ? part.lines : part.additions;
      for (let i = 0; i < count; i++) lines[line++ - 1] = (file.additionLines[part.additionLineIndex + i] ?? "").replace(/\r?\n$/, "");
    }
  }
  return lines;
}
