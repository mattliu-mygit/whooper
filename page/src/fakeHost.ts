import manifest from "../../prompting-time-plugin.json";
import settingsSchema from "../../schemas/settings.json";
import * as fixtures from "./fixtures";
import type { FileDiffMetadata } from "solid-ditto";
import { readPatch, showsLine } from "./patch";
import {
  CallError,
  callArgsRefusal,
  fixIncluded,
  MAX_CALLS_IN_FLIGHT,
  PROTOCOL_VERSION,
  readPageMessage,
  type Ask,
  type AskChat,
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
  type HostMessage,
  type HostUpdate,
  type ListedReview,
  type Overview,
  type PlacesRewrite,
  type ExplainRecord,
  type CodeExplainRecord,
  type CodeExplanation,
  type PageMessage,
  type PrDetails,
  type Processes,
  type QueuedRequest,
  type QueuedReview,
  type RequestedPr,
  type RequestResult,
  type RoundStep,
  type ReviewList,
  type MessageEdit,
  type PrComment,
  type PostedMessage,
  type DecisionChange,
  type ReviewDecision,
  type Shown,
  type StuckItem,
  type Submitted,
  type UserStart,
  type WhooperStatus,
} from "./protocol";
import { commentLabel, startWords } from "./text";

// A stand-in for Prompting Time, for development (dev/index.html) and the page's tests. It runs the
// page's calls of the manifest's actions on the invented reviews in fixtures.ts the way Whooper's
// commands would: drafts change by whooper-draft's rules and refusals, a submit builds
// whooper-submit's request and asks confirmSubmit first, or is refused as whooper-submit refuses a
// comment outside the diff, an unsafe approval, or an @-mention, an ask answers at once, settings
// save by whooper-settings set's checks and refusals, and park, remove, retry, pause, and resume
// change what status, reviews, and show-review print, after which it says which files changed;
// given --item for several reviews, they act on each and print each one's result, as Whooper does.
// It refuses an action the manifest does not declare, as Prompting Time does, answers a call past
// Prompting Time's limits (MAX_CALL_ARGS, MAX_CALL_ARGS_LENGTH, MAX_CALLS_IN_FLIGHT, which Prompting
// Time since c64fd8c queues past instead) with Prompting Time's error, recording it in `limited`, and
// opens a URL only
// as Prompting Time would: https, of an origin the manifest's page.open_urls lists, and a file only
// under FAKE_STATE's folders that page.open_files lists, of an image or PDF type. It reaches no
// Whooper, GitHub, or model.

export interface FakeHostOptions {
  /** Prompting Time's confirmation: gets the text it would show for the request whooper-submit
   * --print wrote, and returns whether the user confirmed. Without it every submit is cancelled. A
   * request whooper-submit --print refuses never reaches it. */
  confirmSubmit?: (text: string) => boolean | Promise<boolean>;
  /** Why whooper-submit --with-fixes won't push the fixes at all, as for a fork whose author doesn't
   * let maintainers push to it; then the fixed comments address nothing. Without it the fixes push. */
  wontPush?: string;
  /** Prompting Time's confirmation of an edit of the posted review's message: gets the text it would
   * show for the request whooper review-message edit --print wrote, and returns whether the user
   * confirmed. Without it every edit is cancelled. */
  confirmEdit?: (text: string) => boolean | Promise<boolean>;
  /** Prompting Time's confirmation of a comment on the PR: gets the text it would show for the
   * request whooper review-message comment --print wrote, and returns whether the user confirmed.
   * Without it every comment is cancelled. */
  confirmComment?: (text: string) => boolean | Promise<boolean>;
  /** Prompting Time's confirmation of an answer to an approval a review's agent waits on
   * (answer-approval): gets the text it would show for the request whooper approval --print wrote, and
   * returns whether the user confirmed. Without it every answer is cancelled. */
  confirmApproval?: (text: string) => boolean | Promise<boolean>;
  /** Prompting Time's confirmation of an approval or a withdrawal of one (approve-review,
   * withdraw-approval): gets the text it would show for the request whooper review-decision --print
   * wrote, and returns whether the user confirmed. Without it every change is cancelled. */
  confirmDecision?: (text: string) => boolean | Promise<boolean>;
  /** The PR's head on GitHub, by run, which review-decision reads and an approval approves; without
   * it, the commit the posted review was on. Read at each call, so a test can move it. */
  prHead?: (runId: string) => string;
  /** What GitHub says when it refuses to dismiss an approval, such as "HTTP 403: Must have admin
   * rights to Repository.", after which withdraw-approval requests changes instead; without it
   * GitHub dismisses it. */
  dismissRefused?: string;
  /** GitHub's answer to a confirmed submit, after whooper-submit claimed submit.json, saying posting,
   * which the page hears of as a changed file: resolves once it posted, or rejects with why posting
   * failed, after which the claim is gone as whooper-submit deletes it; without it, it posts at once. */
  post?: (runId: string) => Promise<void> | void;
  /** The route the host opens once the page is ready, as when the user opened a row in Prompting Time. */
  openOnReady?: string;
  /** Whether Prompting Time shows light or dark, which the host says once the page is ready, before the route. */
  theme?: "light" | "dark";
  /** Top-level fields of what show-review prints, by run ID, that replace the fixture's, as a test's
   * variation of a review, such as one without connections. */
  shown?: Record<string, Partial<Shown>>;
  /** What whooper show --capture prints for each side of a capture's frame, by
   * "<run-id>/<capture>/<frame>/<side>"; a side it leaves out has no file. */
  captureSides?: Record<string, CaptureSide>;
  /** The lines of path at run runId's head, which whooper show --file prints from; without it, the
   * patch's lines and invented ones between them. */
  fileLines?: (runId: string, path: string) => string[];
  /** Top-level fields of what status prints that replace the fixture's, as a test's variation of the
   * status, such as an older Whooper's without rounds_by_day. Its reviews and items are every review
   * whooper-reviews lists; status, as Whooper's, lists at most 50 items. */
  status?: Partial<WhooperStatus>;
  /** Parts of what whooper processes prints that replace the fixture's (fixtures.processes); the
   * status's stuck counts its stuck items unless `status` sets it. */
  processes?: Partial<Processes>;
  /** What whooper-settings get prints, in place of the fixture's settings. */
  settings?: Record<string, unknown>;
  /** The runs whose PRs the fake check's sync finds merged, which puts their reviews in Done. */
  syncMerged?: string[];
  /** What whooper check prints once its round started the reviews that may start; "Nothing new to
   * review" without it. */
  checked?: string;
  /** What the page's check of run `runId`'s PR head (sync --run) finds: fields of what show-review
   * prints from then on, such as a since_impact, or null for a check that reads no PR, as for an
   * earlier review. Without it, every check reads no PR. */
  checkHead?: (runId: string) => Partial<Shown> | null;
  /** The error a call of action with args fails with instead of running, as whooper-rerun's when gh
   * can't reach GitHub; null runs it. For park, remove, and retry it is asked for each run, with the
   * run ID first, as for a call that names one run. */
  refuse?: (action: string, args: string[]) => string | null;
  /** What a call of action with args waits for before it runs, as a slow command keeps the page
   * waiting; undefined runs it at once. */
  wait?: (action: string, args: string[]) => Promise<void> | undefined;
  /** Whether whooper ask starts a new question as an Ask conversation on eevee-chat, as it does for
   * every conversation the user starts, rather than as a saved ask, as an older Whooper did. */
  askChats?: boolean;
  /** Whether a chat's turn about `text` asks for an approval, "Run make test", before it answers. */
  chatApproval?: (text: string) => boolean;
  /** What whooper explain-code saves for `name` in path; a canned explanation without it. */
  codeExplanation?: (path: string, name: string) => CodeExplanation;
  /** What whooper-ask answers to question, with the ask's arguments after it; without it, a sentence
   * that names the question. */
  answer?: (question: string, args: string[]) => string;
  /** Why the Ask panel's whooper-ask run gives no answer to question, after it saved the ask as
   * asking and waited for `wait`, which saves the ask as failed; null answers. A refusal before
   * whooper-ask starts, which saves nothing, is `refuse`'s. */
  askFails?: (question: string, args: string[]) => string | null;
  /** What whooper request finds for text, in place of the fake's own: the invented stack of
   * fixtures.requestStack for a reference to one of its PRs or a description that says stack or ledger,
   * and the merged fixtures.mergedRequest for #290. */
  request?: (text: string) => RequestedPr[];
  /** Opens a URL the page may open, as Prompting Time hands it to the user's browser; without it the
   * fake host only records it in `opened`. */
  openUrl?: (url: string) => void;
  /** "unanswered" drops each open_file, as a Prompting Time from before open_file does. */
  openFile?: "unanswered";
  /** What Prompting Time answers when the page asks it to start whooper-run: null once it runs, else
   * why it did not start it, such as a missing program. Without it, null. */
  start?: () => string | null;
  /** How the fake whooper run starts a review the user queued, which the fake never runs: started,
   * whose row then says it starts, or waits for a slot behind `ahead` others; unless paused, which
   * holds every one. Without it each waits behind none. */
  userStart?: { start: "started" | "waits"; ahead?: number };
  /** The stacks whooper reviews gives with the reviews, every PR of each, those its reviews' saved
   * stacks know beyond the list's; without it, none, as from an older Whooper. */
  stacks?: ReviewList["stacks"];
}

/** The angles whooper swarm's agents take, in order (src/swarm.rs). */
const SWARM_ANGLES: SwarmAngle[] = [
  { angle: "inputs", title: "Edge-case inputs" },
  { angle: "failures", title: "Failure paths" },
  { angle: "concurrency", title: "Concurrency and ordering" },
  { angle: "callers", title: "Callers and stored data" },
  { angle: "trust", title: "Trust boundaries" },
  { angle: "tests", title: "The PR's own tests" },
];

/** The actions prompting-time-plugin.json declares. */
const DECLARED = new Set(manifest.actions.map((action) => action.name));

/** The origins prompting-time-plugin.json lets the page open, such as https://github.com. */
const OPEN_URLS: readonly string[] = manifest.page.open_urls;

/** Prompting Time's check of an open_url: the URL when it is https and its origin is one the manifest
 * lists exactly, else the refusal in Prompting Time's words. */
function allowedUrl(text: string): string {
  let url: URL;
  try {
    url = new URL(text);
  } catch {
    throw new Error(`Prompting Time opens only a full https URL, and ${JSON.stringify(text.slice(0, 200))} is not a URL.`);
  }
  if (url.protocol !== "https:") throw new Error(`Prompting Time opens only https URLs, not ${url.protocol} ones.`);
  if (!OPEN_URLS.includes(url.origin))
    throw new Error(`${manifest.title}'s manifest does not list ${url.origin} in page.open_urls, so Prompting Time did not open it.`);
  return url.href;
}

/** The state folder whose files the fake whooper show names, as ~/.local/state/whooper. */
export const FAKE_STATE = "/fake-home/.local/state/whooper";

/** The folders of FAKE_STATE whose files prompting-time-plugin.json lets the page open. */
const OPEN_FILES: readonly string[] = manifest.page.open_files.map((folder) => `${FAKE_STATE}/${folder}/`);

/** Prompting Time's check of an open_file, without the symlinks the fake has none of: path when it is
 * under a folder page.open_files lists and of an image or PDF type, else the refusal in its words. */
function allowedFile(path: string): string {
  if (path.split("/").includes("..") || !OPEN_FILES.some((folder) => path.startsWith(folder)))
    throw new Error(`${path} is outside the folders ${manifest.title}'s manifest lists in page.open_files, so Prompting Time did not open it.`);
  if (!/\.(png|jpe?g|gif|webp|avif|heic|tiff?|bmp|pdf)$/i.test(path)) throw new Error(`Prompting Time opens only images and PDFs, and ${path} is not one.`);
  return path;
}

/** The extension Whooper saves an image type with, as src/description.rs names its files. */
const EXTENSIONS: Record<string, string> = { "image/png": "png", "image/jpeg": "jpg", "image/gif": "gif", "image/webp": "webp", "image/avif": "avif", "image/svg+xml": "svg" };

/** The groups whose reviews wait on the user, which whooper-reviews lists however old. */
const NEEDS_YOU = new Set(manifest.status.groups.filter((group) => group.needs_you).map((group) => group.id));

/** Status format 2 lists at most this many items. */
const STATUS_ITEMS = 50;

/** Whooper's comment marker and the message of an approval left without one (lib/whooper.py). */
const VETTED = "AI comment (vetted)";
const PRE_APPROVAL = "Pre-approving to unblock";
/** Stands in for whooper-submit's @-mention rule (mentions in src/submit.rs), close enough for the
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

/** The drafts whooper-draft prints before any change (read_drafts in src/submit.rs): every finding on a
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

/** check_schema in lib/whooper.py, for the keywords schemas/settings.json uses: the first place value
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

/** write_settings in lib/whooper.py: the settings with the given JSON's merged in, or its refusal:
 * values that break the schema, or a schedule whooper-run could not follow. */
function saveSettings(current: Record<string, unknown>, json: string): Record<string, unknown> {
  let values: unknown;
  try {
    values = JSON.parse(json);
  } catch (e) {
    throw new Error(`whooper-settings: the values are not JSON: ${(e as Error).message}`);
  }
  const problem = schemaProblem(values, settingsSchema as SchemaNode, "settings");
  if (problem) throw new Error(`whooper-settings: ${problem}`);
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
    throw new Error('whooper: [schedule] start and end take a 24-hour time such as "18:00"; see config.toml');
  if (schedule.days.length === 0 || minutes(schedule.start) >= minutes(schedule.end))
    throw new Error("whooper: [schedule] needs at least one day and an end after its start; see config.toml");
  return merged;
}

export function createFakeHost(send: (message: HostMessage) => void, options: FakeHostOptions = {}) {
  // A test's findings and drafts stand for the run's own, which drafts and submits read too.
  const records = new Map(
    fixtures.reviewRecords().map((record) => {
      const { findings, drafts } = options.shown?.[record.run_id] ?? {};
      return [record.run_id, { ...record, ...(findings ? { findings } : {}), ...(drafts ? { drafts } : {}) }];
    }),
  );
  const drafts = new Map<string, Drafts>();
  /** Each run's saved asks once the page asked about it: the record's, or a test's in their place,
   * and the page's, which show-review lists. */
  const asks = new Map<string, Ask[]>();
  /** The steps of a running review that stepReview wrote. */
  const activities = new Map<string, ActivityStep[]>();
  /** Each run's captures since whooper capture started one, which replace those options.shown gives. */
  const captures = new Map<string, Capture[]>();
  /** Each run's fixes since whooper fixes started a job, which replace those options.shown gives. */
  const fixes = new Map<string, Fixes>();
  /** Each run's Ask queues once the page saved one, as whooper ask --queue keeps asks/queue.json. */
  const queues = new Map<string, Record<string, string[]>>();
  // whooper rewrite-places's records by run, and the overviews it rewrote.
  const rewrites = new Map<string, PlacesRewrite>();
  const rewritten = new Map<string, Overview>();
  // whooper explain's records by run.
  const explains = new Map<string, ExplainRecord>();
  // whooper explain-code's records by run, oldest first.
  const codeExplains = new Map<string, CodeExplainRecord[]>();
  /** Each run's Ask conversations on eevee-chat, which whooper ask starts with options.askChats. */
  const chats = new Map<string, AskChat[]>();
  function chatsOf(runId: string): AskChat[] {
    if (!chats.has(runId)) chats.set(runId, structuredClone(options.shown?.[runId]?.chats ?? []));
    return chats.get(runId)!;
  }
  // What ends the wait of each ask being answered, by "<run-id> <id>", for --stop.
  const stops = new Map<string, () => void>();
  function asksOf(runId: string): Ask[] {
    if (!asks.has(runId)) asks.set(runId, structuredClone(options.shown?.[runId]?.asks ?? record(runId, "whooper-ask").asks));
    return asks.get(runId)!;
  }
  /** Saves ask `id` of run `runId` changed, as whooper-ask rewrites asks/<id>.json. */
  /** The runs whooper stop stopped. */
  const stopped = new Set<string>();
  function saveAsk(runId: string, ask: Ask) {
    asks.set(runId, asksOf(runId).map((a) => (a.id === ask.id ? ask : a)));
    changed([`runs/${runId}/asks/${ask.id}.json`]);
  }
  const submitted = new Map<string, string>();
  /** The event and message each submit posted, by run. */
  const postedRequests = new Map<string, { event: "APPROVE" | "COMMENT"; body: string }>();
  /** submit.json of each run whose submit pushed the fixes and failed to post the review, once
   * whooper submit --post-only posted it or --posted-by-hand recorded that the user did, by run. */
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
  // Whooper's intent.json, a park and a mark as done hold the PR, owner/repo#12, whichever of its runs
  // was named; the fake marks a removal on the run.
  const start = { ...fixtures.status(), ...options.status }.reviews;
  const prOf = (review: { repo: string | null; pr: number | null }) => `${review.repo}#${review.pr}`;
  /** The PRs the page parked (whooper park). */
  const parked = new Set(start.filter((review) => review.hold === "parked").map(prOf));
  /** The PRs the page marked done (whooper done), which the fake holds at every head. */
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
  let lastSync: WhooperStatus["sync"] | undefined;
  /** What each run's check of its PR head found, which show-review prints from then on. */
  const headFound = new Map<string, Partial<Shown>>();
  let paused = false;
  /** The reviews whooper request queued, by owner/repo#n, which the fake never starts. */
  const requested = new Map<string, QueuedRequest>();
  /** The step of the round the page's check started, while it runs, as whooper-status gives it. */
  let roundStep: RoundStep | null = null;

  /** How the fake whooper run starts a review the user queued now (userStart), as status words it. */
  const userStart = (): { start: UserStart; ahead: number } => {
    if (paused) return { start: "paused", ahead: 0 };
    const how = options.userStart ?? { start: "waits" };
    return how.start === "started" ? { start: "starting", ahead: 0 } : { start: "waits", ahead: how.ahead ?? 0 };
  };
  /** What whooper rerun or whooper request prints of how a review it queued starts. */
  const startedLine = () => {
    const { start, ahead } = userStart();
    if (start === "starting") return { word: "started" as const, tail: "" };
    if (start === "paused") return { word: "paused" as const, tail: "; Whooper is paused, and whooper resume starts it" };
    return { word: "waits" as const, tail: `; it starts when a review finishes${ahead > 0 ? ` (${ahead} ahead)` : ""}`, ahead };
  };

  /** What whooper request prints for text, and with --queue queues each --pick, or each selected PR. */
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
        throw new Error(`whooper-request: found no pull requests for “${text}”: example-org/widgets#${refs[0]}: GitHub has no such pull request`);
      }
      if (/stack|ledger/i.test(text)) return stack;
      throw new Error(`whooper-request: the agent found no pull requests for “${text}”: none: no open pull request fits`);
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
      // A pick it can't queue says why, and the others queue, as Whooper's do.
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
    // As whooper-reviews finds them, the queued PRs of one request that link by branch are a stack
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
    if (queue && queued === 0 && refused.length > 0) throw new Error(`whooper-request: ${refused.join("; ")}`);
    if (queue) changed(prs.filter((pr) => pr.queued).map((pr) => `rechecks/${pr.repo.replace("/", "-")}-${pr.pr}.json`));
    const resolved = refs.length > 0 ? "refs" : "agent";
    return { format: 1, text: text.trim(), resolved_by: resolved, prs, notes: refused, ...(queue ? { queued, started } : {}) };
  }
  let settings = options.settings ?? fixtures.settings();
  /** The exit code of each submit whooper-submit --print refused, in order. */
  const refusals: number[] = [];
  /** Every message the page sent that fits the protocol, in order. */
  const received: PageMessage[] = [];
  /** Why Prompting Time's limits refused each call that passed them, in order, which a test expects none of. */
  const limited: string[] = [];
  /** How many of the page's calls run now, of MAX_CALLS_IN_FLIGHT, and the most that ran at once. */
  let inFlight = 0;
  let mostInFlight = 0;
  /** Every URL the host opened for the page, in order. */
  const opened: string[] = [];
  /** Every file the host opened for the page, in order. */
  const openedFiles: string[] = [];

  const post = (update: HostUpdate) => send({ ...update, version: PROTOCOL_VERSION });

  function record(runId: string, command = "whooper-show") {
    const found = records.get(runId);
    if (!found) throw new Error(`${command}: no run ${runId} in the state folder's runs`);
    return found;
  }

  /** What park, remove, and retry read of a run: its record, or for a review a test's status lists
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

  function draftsOf(runId: string, command = "whooper-draft"): Drafts {
    if (!drafts.has(runId)) drafts.set(runId, structuredClone(record(runId, command).drafts ?? firstDrafts(findingsOf(runId, command))));
    return drafts.get(runId)!;
  }

  /** The failed cleanups whooper cleanup ran again, which succeeded. */
  const cleaned = new Set<string>();
  /** The checkout folders whose pending teardown script whooper cleanup --pending ran. */
  const tornDown = new Set<string>();
  /** The processes whooper processes --stop stopped, by their IDs in the list. */
  const stoppedProcesses = new Set<string>();
  /** Whether whooper processes --clear removed what was left behind. */
  let leftCleared = false;

  /** What bin/whooper-status --json prints, with the user's marks and submissions since. */
  function status(): WhooperStatus {
    const all = marked();
    return {
      ...all,
      stuck: options.status?.stuck ?? processes().stuck.length,
      items: all.items.slice(0, STATUS_ITEMS),
      truncated: all.items.length > STATUS_ITEMS,
    };
  }

  /** What bin/whooper processes --json prints, without what the page's buttons ended since: the failed
   * cleanups whooper cleanup ran again, the pending ones it ran, the unposted reviews posted or marked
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

  /** whooper processes --stop <id> and --clear: stops what the list shows as id, a stalled review's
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
    if (flag !== "--stop" || !id || args.length !== 2) throw new CallError("whooper-processes: usage: whooper processes --stop <id> | --clear", { exit_code: 1 });
    const stalled = listed.stuck.some((item) => item.kind === "stalled" && `review:${item.run_id}` === id);
    const item = listed.running.find((running) => running.id === id);
    if (!item && !stalled) throw new CallError(`whooper-processes: nothing that runs now is ${id}`, { exit_code: 1 });
    if (item && ["run", "round", "host", "reaper", "teardown_watcher"].includes(item.kind))
      throw new CallError(`whooper-processes: ${item.title} ends on its own`, { exit_code: 1 });
    stoppedProcesses.add(id);
    changed(["locks"]);
    return item?.kind === "keeper" ? `deleted the sandbox ${id.slice("keeper:".length)}\n` : `stopped ${item?.title ?? id}\n`;
  }

  /** What bin/whooper reviews prints: each PR's newest review, when it started since --since, always
   * without it, or when its item waits on the user. */
  function reviewList(args: string[]): ReviewList {
    const since = args[0] === "--since" ? args[1] : null;
    const all = marked();
    const items = new Map(all.items.map((item) => [item.id, item]));
    const prs = new Set<string>();
    // As whooper reviews leaves out a PR's newest review before since that waits on no one, and gives
    // it in stack_reviews when the PR is in one of the stacks.
    const left: ListedReview[] = [];
    const inStacks = new Set(Object.values(options.stacks ?? {}).flatMap((stacks) => Object.values(stacks).flatMap((stack) => stack.prs.map((p) => `${p.repo}#${p.pr}`))));
    return {
      since,
      // As whooper reviews lists them: a parked one in Parked, which reruns it or unparks it.
      requests: [...requested.values()].map((r) => {
        const { start, ahead } = userStart();
        if (parked.has(prOf(r))) return { ...r, runs_now: false, start, ahead, words: "parked", group: "parked" as const, actions: ["retry"] };
        return { ...r, runs_now: roundStep !== null, start, ahead, words: startWords("Review", start, ahead), group: "reviewing" as const, actions: ["park", "unqueue"] };
      }),
      queued: all.queued ?? [],
      reviews: all.reviews.flatMap((review) => {
        const pr = `${review.repo}#${review.pr}`;
        // As whooper reviews lists local work: one review per checkout and branch, not per PR.
        const key = review.local ? `${review.repo} ${review.local.path} ${review.local.branch}` : pr;
        if (prs.has(key)) return [];
        prs.add(key);
        const item = items.get(review.run_id) ?? null;
        const inSpan = since === null || Date.parse(review.started_at) >= Date.parse(since);
        if (inSpan || (item !== null && NEEDS_YOU.has(item.group))) return [{ ...review, item }];
        if (inStacks.has(pr)) left.push({ ...review, item, stack: null });
        return [];
      }),
      ...(options.stacks ? { stacks: options.stacks, stack_reviews: left } : {}),
    };
  }

  /** The status with the user's marks and submissions since, its items all of them. */
  function marked(): WhooperStatus {
    const base: WhooperStatus = { ...fixtures.status(), ...structuredClone(options.status) };
    if (base.cleanups) base.cleanups = base.cleanups.filter((c) => !cleaned.has(c.id));
    for (const review of base.reviews) {
      review.hold = parked.has(prOf(review)) ? "parked" : done.has(prOf(review)) ? "done" : null;
      if (merged.has(review.run_id)) review.pr_state = "merged";
      review.removed_by_user = removed.has(review.run_id);
      if (submitted.has(review.run_id)) review.submitted = { event: decisionChanges.get(review.run_id)?.at(-1)?.to ?? draftsOf(review.run_id).event, at: "2031-07-27T15:40:00-07:00" };
      const ended = unpostedEnded.get(review.run_id);
      if (ended) review.submitted = { event: ended.request?.event ?? "COMMENT", at: "2031-07-27T15:40:00-07:00" };
      if (review.hold || review.removed_by_user || review.submitted || merged.has(review.run_id)) review.needs_you = false;
      // A review whooper stop stopped fails, as stopped by the user, with no progress.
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
      item.actions = item.actions?.map((action) => (action === "review-anyway" ? "retry" : action));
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
    // As status_v2 in lib/whooper.py words it, a cause that stops every review outranks a pause.
    base.paused = paused;
    if (paused && !base.blocked) base.agent = { words: "Paused", dot: "idle" };
    return base;
  }

  /** What bin/whooper-show <run-id> prints, with the edits of the posted message in its submitted; a
   * review that ended well without its steps, which only --activity reads. */
  function show(runId: string): Shown {
    const shown = shownAsSaved(runId);
    if (shown.outcome === "reviewed" || shown.outcome === "not_reviewed") {
      delete shown.activity;
      delete shown.setup_tail;
    }
    if (messageEdits.has(runId) && shown.submitted) shown.submitted = { ...shown.submitted, message_edits: structuredClone(messageEdits.get(runId)!) };
    if (addedComments.has(runId) && shown.submitted) shown.submitted = { ...shown.submitted, added_comments: structuredClone(addedComments.get(runId)!) };
    if (decisionChanges.has(runId) && shown.submitted)
      shown.submitted = { ...shown.submitted, decision_changes: [...(shown.submitted.decision_changes ?? []), ...structuredClone(decisionChanges.get(runId)!)] };
    return shown;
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
      asks: structuredClone(r.asks),
      ask_queue: {},
      submitted: submitted.has(runId)
        ? { status: "posted", request: postedRequests.get(runId), response: { id: 1, html_url: `https://github.com/${r.repo}/pull/${r.pr}#pullrequestreview-1` } }
        : posting.has(runId)
          ? { status: "posting" }
          : null,
      cause: r.cause,
      head_sha: r.head_sha,
      hold: parked.has(prOf(r)) ? "parked" : null,
      removed_by_user: removed.has(runId),
      overview: null,
      overview_problems: [],
      overview_dropped: null,
      commits_since_review: null,
      co_change: [],
      connections: null,
      test_gaps: null,
      examples: null,
      places_patch: null,
      places_rewrite: null,
      ...structuredClone(r.extras),
      ...structuredClone(options.shown?.[runId]),
      ...(asks.has(runId) ? { asks: structuredClone(asks.get(runId)!) } : {}),
      ...(chats.has(runId) ? { chats: structuredClone(chats.get(runId)!) } : {}),
      ...(activities.has(runId) ? { activity: structuredClone(activities.get(runId)!) } : {}),
      ...(captures.has(runId) ? { captures: structuredClone(captures.get(runId)!) } : {}),
      ...fixesShown(runId),
      ...(queues.has(runId) ? { ask_queue: structuredClone(queues.get(runId)!) } : {}),
      ...(rewritten.has(runId) ? { overview: structuredClone(rewritten.get(runId)!) } : {}),
      ...(rewrites.has(runId) ? { places_rewrite: structuredClone(rewrites.get(runId)!) } : {}),
      ...(explains.has(runId) ? { explain: structuredClone(explains.get(runId)!) } : {}),
      ...(codeExplains.has(runId) ? { code_explains: structuredClone(codeExplains.get(runId)!) } : {}),
      ...(readDetails.has(runId) ? { pr_details: structuredClone(readDetails.get(runId)!) } : {}),
      ...structuredClone(headFound.get(runId)),
      ...(unpostedEnded.has(runId) ? { unposted: null, submitted: structuredClone(unpostedEnded.get(runId)!) } : {}),
    };
  }

  /** whooper show <run-id> --file <path> --side head --lines <first>-<last>: lines of a file the
   * run's patch changes, at its head: options.fileLines's, or else the patch's own lines in its hunks
   * and an invented line between them, to 40 lines past the last hunk, with whooper show's refusals. */
  function fileLines(runId: string, rest: string[]): FileLines {
    const [, path, , side, , range] = rest;
    const shown = show(runId);
    const file = readPatch(shown.diff ?? "").files.find((f) => f.path === path);
    if (!file || side !== "head") throw new CallError(`whooper-show: ${path} is not a file the review's diff changes, at its ${side}`);
    const [start, end] = (range ?? "").split("-").map(Number);
    if (!(start >= 1 && end >= start)) throw new CallError(`whooper-show: --lines takes <first>-<last>, such as 40-59, not ${range}`);
    const all = options.fileLines?.(runId, path) ?? inventedLines(file.diff);
    return { path, side: "head", commit: shown.head_sha ?? "", start, end: Math.max(Math.min(end, all.length), start - 1), total: all.length, lines: all.slice(start - 1, end) };
  }

  /** whooper draft's check of a place's ID for add --from-place and dismiss: a place of the run's
   * overview with a suggested comment. */
  function suggestingPlace(runId: string, id: string) {
    if (!show(runId).overview?.places.some((p) => p.id === id && p.suggested_comment))
      throw new Error(`whooper-draft: the run's overview has no place ${id} with a suggested comment`);
  }

  /** change_drafts in lib/whooper.py: one change, with its refusals; no change prints the drafts. */
  function draft(runId: string, op?: string, ...rest: string[]): Drafts {
    const current = draftsOf(runId);
    if (op === undefined) return structuredClone(current);
    if (submitted.has(runId)) throw new Error(`whooper-draft: ${runId} was already submitted; see its submit.json`);
    if (op === "include" || op === "leave-out" || op === "include-fix" || op === "leave-out-fix" || op === "text") {
      const [finding, text] = rest;
      if (op === "text" && !text?.trim()) throw new Error("whooper-draft: the text is empty; to drop the comment, leave the finding out");
      const result = findingsOf(runId, "whooper-draft");
      const ids = [
        ...result.findings.map((f) => f.id),
        ...dropped(result, current).map((d) => d.id),
        ...replies(result, current).map((r) => r.id),
        ...(current.comments ?? []).map((c) => c.id),
      ];
      if (!ids.includes(finding)) throw new Error(`whooper-draft: the run has no finding ${finding}; its findings are ${ids.join(", ") || "none"}`);
      const choice = (current.findings[finding] ??= { included: false });
      if (op === "text") choice.text = text;
      else if (op.endsWith("-fix")) choice.fix_included = op === "include-fix";
      else choice.included = op === "include";
    } else if (op === "remove") {
      const [id] = rest;
      const result = findingsOf(runId, "whooper-draft");
      if ([...dropped(result, current), ...replies(result, current)].some((d) => d.id === id)) {
        (current.discarded ??= []).push(id);
        delete current.findings[id];
        changed([`runs/${runId}/drafts.json`]);
        return structuredClone(current);
      }
      if (findingsOf(runId, "whooper-draft").findings.some((f) => f.id === id))
        throw new Error(`whooper-draft: ${id} is Whooper's finding, which stays in the review's record; leave it out with whooper draft <run-id> leave-out ${id}`);
      const at = (current.comments ?? []).findIndex((c) => c.id === id);
      if (at < 0) throw new Error(`whooper-draft: the run has no added comment ${id}`);
      current.comments!.splice(at, 1);
      delete current.findings[id];
    } else if (op === "dismiss") {
      const [place] = rest;
      suggestingPlace(runId, place);
      if (!(current.dismissed ??= []).includes(place)) current.dismissed.push(place);
    } else if (op === "add") {
      const flag = rest.indexOf("--from-ask");
      const fromAsk = flag >= 0 ? rest.splice(flag, 2)[1] : undefined;
      const chatFlag = rest.indexOf("--from-chat");
      const fromChat = chatFlag >= 0 ? rest.splice(chatFlag, 2)[1] : undefined;
      if (fromChat !== undefined && !chatsOf(runId).some((c) => c.id === fromChat))
        throw new Error(`whooper-draft: the run has no Ask conversation ${fromChat}; --from-chat takes the id of one of its chats`);
      const placeFlag = rest.indexOf("--from-place");
      const fromPlace = placeFlag >= 0 ? rest.splice(placeFlag, 2)[1] : undefined;
      if (fromPlace !== undefined) suggestingPlace(runId, fromPlace);
      const [path, side, line, text] = rest;
      const file = readPatch(record(runId).patch ?? "").files.find((f) => f.path === path);
      if (side !== "LEFT" && side !== "RIGHT") throw new Error(`whooper-draft: the side is ${side}, not LEFT (a deleted line) or RIGHT`);
      if (!text?.trim()) throw new Error("whooper-draft: the comment's text is empty");
      const at = { id: "", path, line: Number(line), side, in_diff: true, title: "", draft: "", kind: "comment" } as const;
      if (!file || !showsLine(file, at))
        throw new Error(`whooper-draft: ${path}:${line} (${side}) is outside the PR's diff, where GitHub takes no comment; make the point in the review's message`);
      const result = findingsOf(runId, "whooper-draft");
      const taken = new Set([...result.findings.map((f) => f.id), ...(result.dropped ?? []).map((d) => d.id), ...(current.comments ?? []).map((c) => c.id)]);
      let k = 1;
      while (taken.has(`you-${k}`)) k++;
      const id = `you-${k}`;
      const origin = fromChat
        ? { origin: "ask" as const, chat: fromChat }
        : fromAsk
        ? { origin: "ask" as const, ask: Number(fromAsk) }
        : fromPlace
          ? { origin: "place" as const, place: fromPlace }
          : { origin: "user" as const };
      (current.comments ??= []).push({ id, path, line: Number(line), side, text, ...origin });
      current.findings[id] = { included: true };
    } else if (op === "message") current.message = rest[0] ?? "";
    else if (op === "approve" || op === "comment") current.event = op === "approve" ? "APPROVE" : "COMMENT";
    else throw new Error(`whooper-draft: unknown change ${op}`);
    changed([`runs/${runId}/drafts.json`]);
    return structuredClone(current);
  }

  /** whooper-submit --print's request, and the text Prompting Time's confirmation would show for it,
   * or its refusal of an included comment on a line outside the PR's diff (exit 14), and without the
   * flag that allows it, of an approval of a run that is not safe to approve (exit 11) or of an
   * @-mention (exit 12), which it checks in that order. */
  function submitRequest(
    runId: string,
    flags: string[],
  ): { text: string; request: { event: "APPROVE" | "COMMENT"; body: string } } | { refused: 11 | 12 | 14; stderr: string } {
    if (submitted.has(runId) || posting.has(runId)) throw new Error(`whooper-submit: ${runId} was already submitted; see its submit.json`);
    const { repo, pr } = record(runId, "whooper-submit");
    const findings = findingsOf(runId, "whooper-submit");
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
    if (flags.includes("--with-fixes") && fixed.length === 0) throw new Error("whooper-submit: nothing pushed or posted: --with-fixes, but the drafts include no fix");
    const included = [...findings.findings, ...candidates].filter((f) => choices.findings[f.id]?.included && !fixed.includes(f.id));
    // A carried comment whose line is gone is on no line of the diff.
    const lost = (choices.comments ?? [])
      .filter((c) => c.line === null && choices.findings[c.id]?.included)
      .map((c) => ({ id: c.id, path: c.path, line: 0, title: c.title ?? "Your comment" }));
    const outside = [...included.filter((f) => !f.in_diff), ...lost];
    if (outside.length > 0)
      return {
        refused: 14,
        stderr: `whooper-submit: nothing posted: these included comments are on lines outside the PR's diff, where GitHub takes no comment, so it would refuse the whole review:\n${outside.map((f) => `  finding ${f.id}: ${f.title} (${f.path}${f.line ? `:${f.line}` : ""})\n`).join("")}Leave them out with bin/whooper-draft, or make their point in the review's message.\n`,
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
        "whooper-submit: nothing to submit: the drafts include no comment, have no message, and do not approve; change them with bin/whooper-draft",
      );
    const message =
      choices.event === "APPROVE" && !choices.message.trim() ? (comments.length > 0 ? PRE_APPROVAL : "") : choices.message;
    const unsafe = concerns(findings, choices, options.wontPush ? [] : fixed);
    if (choices.event === "APPROVE" && unsafe.length > 0 && !flags.includes("--approve-anyway"))
      return {
        refused: 11,
        stderr: `whooper-submit: nothing posted: the review approves the PR, and Whooper judges it not safe to approve:\n${unsafe.map((c) => `  ${c}\n`).join("")}On the review's page in Prompting Time, close this and press Approve anyway or Post as comment. From a terminal, pass --approve-anyway, or make the review a comment with bin/whooper draft <run-id> comment.\n`,
      };
    const places: [string, string][] = [...comments.map((c): [string, string] => [`in the comment on ${c.path}:${c.line}`, c.body]), ["in the message", message]];
    const mentioned = places.flatMap(([where, text]) => (text.match(MENTION) ?? []).map((handle) => `  ${handle} ${where}\n`));
    if (mentioned.length > 0 && !flags.includes("--allow-mentions"))
      return {
        refused: 12,
        stderr: `whooper-submit: nothing posted: posting would notify these people or teams on GitHub:\n${mentioned.join("")}If one isn't a person or team, such as a package name or a path, write it in backticks, like \`${mentioned[0].trim().split(" ")[0]}\`, and GitHub notifies no one. To notify them, close this and press Post anyway on the review's page in Prompting Time. From a terminal, pass --allow-mentions.\n`,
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

  /** Parks or unparks the PR of a run, or of owner/repo#12, as whooper park does, and prints what it
   * did. It stops a review that runs; the fake has no review to stop. */
  function park(ref: string, ...flags: string[]): string {
    const named = /^([^/#\s]+\/[^/#\s]+)#(\d+)$/.exec(ref);
    const r = named ? { repo: named[1], pr: Number(named[2]) } : runOf(ref, "whooper-park");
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
    return `parked ${name}; Whooper starts no review of it until bin/whooper park ${ref} --undo`;
  }

  /** Marks the run's PR done, or unmarks it, as whooper done does, and prints what it did. */
  function markDone(runId: string, ...flags: string[]): string {
    const r = runOf(runId, "whooper-done");
    const name = prOf(r);
    const intent = `prs/${r.repo.replace("/", "-")}-${r.pr}/intent.json`;
    if (flags.includes("--undo")) {
      if (!done.delete(name)) return `${name} is not marked done`;
      changed([intent]);
      return `unmarked ${name} as done; its review is back in the section it had`;
    }
    if (r.outcome === "running") throw new Error("whooper-done: the review is still running; mark it done once it ends");
    parked.delete(name);
    done.add(name);
    changed([intent]);
    return `marked ${name} done; new commits bring a re-review, and bin/whooper done ${runId} --undo unmarks it`;
  }

  /** Marks or unmarks a run as whooper-remove does, and prints what it did. */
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

  /** park, remove, or retry on one run, as a call that names it alone. */
  function actOnRun(action: string, runId: string, flags: string[]): string {
    const refusal = options.refuse?.(action, [runId, ...flags]);
    if (refusal) throw new Error(refusal);
    switch (action) {
      case "park":
        return park(runId, ...flags);
      case "remove":
        return mark(removed, "whooper-remove", "removed", runId, ...flags);
      case "done":
        return markDone(runId, ...flags);
      case "stop":
        stopped.add(runId);
        changed([`runs/${runId}/stopped-by-user`]);
        return `stopped ${runId}; the next round retries it, as any failed review, and bin/whooper park ${runId} holds it back`;
      case "unqueue": {
        // As whooper unqueue: the PR's waiting review, a request or one the queue lists, leaves.
        const queued = options.status?.queued ?? [];
        const listed = queued.some((q) => `${q.repo}#${q.pr}` === runId);
        if (!requested.has(runId) && !listed)
          throw new Error(`whooper-unqueue: ${runId} has no review waiting to start; whooper status lists those under queued`);
        requested.delete(runId);
        if (listed) options.status = { ...options.status, queued: queued.filter((q) => `${q.repo}#${q.pr}` !== runId) };
        changed(["rechecks"]);
        return `took ${runId}'s review off the queue; the next poll, sync, or request may queue it again`;
      }
      case "start-now": {
        const all = marked();
        const review = all.reviews.find((r) => r.run_id === runId);
        const queued = review?.next_review ?? all.queued?.find((q) => q.run_id === runId);
        if (!review || !queued?.can_start) throw new Error(`whooper-start: no review of ${runId}'s PR waits to start`);
        startsAsked.add(runId);
        changed([`start-now/${review.repo!.replace("/", "-")}-${review.pr}.json`]);
        const what = `the ${queued.kind} of ${review.repo}#${review.pr} at ${queued.head_sha}`;
        const how = startedLine();
        return how.word === "started" ? `started ${what}` : `queued ${what}${how.tail}`;
      }
      default: {
        // A request with no review yet, by its PR: a rerun unparks it, and it stays queued.
        const request = requested.get(runId);
        if (request && action === "retry") {
          const was = parked.delete(runId);
          changed([`rechecks/${request.repo.replace("/", "-")}-${request.pr}.json`]);
          const how = startedLine();
          const what = `another review of ${runId} at ${request.head_sha}`;
          return `${was ? `unparked ${runId}, and ` : ""}${how.word === "started" ? `started ${what}` : `queued ${what}${how.tail}`}`;
        }
        // retry, and review-anyway, which is whooper rerun --full.
        const r = runOf(runId, "whooper-rerun");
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

  /** park, remove, or retry as Whooper runs them: on the one run ID, printing its line, or on each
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
    `The fake host stands in for whooper-ask here, which would run the review's agent and answer from the review's record, about: ${question}`;
  /** whooper-ask: the Ask panel's question (--json), which it saves as asking before its agent
   * answers, waits for `wait`, then saves answered, or failed as `askFails` says; or Ask why, which
   * prints the answer. --retry <n> asks a saved ask that was interrupted, stopped, or failed again in
   * place. --stop <n> saves an ask being answered as stopped, keeping its answer so far and steps, and
   * the ask's own call then fails. --queue <n> saves the follow-ups queued in conversation n, each
   * --queued, in order. */
  async function ask(args: string[]): Promise<unknown> {
    const refusal = options.refuse?.("ask", args);
    if (refusal) throw new Error(refusal);
    const [runId, ...rest] = args;
    const flag = (name: string) => (rest.includes(name) ? rest[rest.indexOf(name) + 1] : undefined);
    const chatId = flag("--chat");
    if (chatId !== undefined) return chatAction(runId, chatId, rest.filter((_, i) => rest[i] !== "--chat" && rest[i - 1] !== "--chat"));
    const plain = ["--thread", "--retry", "--stop", "--queue", "--resume"].every((f) => !rest.includes(f));
    if (options.askChats && plain && rest.includes("--json")) {
      const id = (chatsOf(runId).length + 1).toString(16).padStart(32, "0");
      const r = record(runId);
      const chat: AskChat = {
        id,
        run_id: runId,
        agent: "claude",
        quote: flag("--quote") ?? null,
        from: flag("--from") ?? null,
        finding: null,
        started_at: new Date().toISOString(),
        context: `Whooper review: ${r.repo}#${r.pr}`,
        chat: { format: 1, id, status: "idle", items: [], queue: [], queue_held: false, context: null },
      };
      chatsOf(runId).push(chat);
      startTurn(runId, chat, rest[0]);
      return { chat: id, state: structuredClone(chat.chat) };
    }
    const queue = flag("--queue");
    if (queue !== undefined) {
      if (!asksOf(runId).some((a) => a.id === Number(queue) && a.thread === a.id))
        throw new Error(`whooper-ask: no saved ask ${queue} in the run's asks to follow up`);
      const queued = rest.filter((_, i) => rest[i - 1] === "--queued");
      const all = { ...(queues.get(runId) ?? structuredClone(options.shown?.[runId]?.ask_queue ?? {})) };
      if (queued.length > 0) all[queue] = queued;
      else delete all[queue];
      queues.set(runId, all);
      changed([`runs/${runId}/asks/queue.json`]);
      return { thread: Number(queue), queued };
    }
    const resume = flag("--resume");
    if (resume !== undefined) {
      const old = asksOf(runId).find((a) => a.id === Number(resume));
      if (!old || old.status !== "asking") throw new Error(`whooper-ask: ask ${resume} is not being answered`);
      const { progress: _, ...going } = old;
      saveAsk(runId, going);
      return structuredClone(going);
    }
    const stop = flag("--stop");
    if (stop !== undefined) {
      const old = asksOf(runId).find((a) => a.id === Number(stop));
      if (!old) throw new Error(`whooper-ask: no saved ask ${stop} in the run's asks to stop`);
      if (old.status !== "asking") throw new Error(`whooper-ask: ask ${stop} is not being answered; it is ${old.status ?? "answered"}`);
      const stopped: Ask = { ...old, status: "stopped" };
      saveAsk(runId, stopped);
      stops.get(`${runId} ${old.id}`)?.();
      return structuredClone(stopped);
    }
    if (!rest.includes("--json")) {
      await options.wait?.("ask", args);
      const question = rest[0];
      return `${options.answer?.(question, rest.slice(1)) ?? fakeAnswer(question)}\n`;
    }
    const saved = asksOf(runId);
    const retry = flag("--retry");
    let asking: Ask;
    if (retry !== undefined) {
      const old = saved.find((a) => a.id === Number(retry));
      if (!old) throw new Error(`whooper-ask: no saved ask ${retry} in the run's asks to retry`);
      if (old.status === "asking") throw new Error(`whooper-ask: ask ${retry} is still being answered, in process 4242`);
      if (old.status !== "interrupted" && old.status !== "failed" && old.status !== "stopped")
        throw new Error(`whooper-ask: ask ${retry} has its answer; ask a follow-up instead`);
      const { partial: _, steps: __, ...again } = old;
      asking = { ...again, status: "asking", answer: null, error: null, started_at: new Date().toISOString() };
      saveAsk(runId, asking);
    } else {
      const thread = flag("--thread");
      if (thread !== undefined && !saved.some((a) => a.id === Number(thread) && a.thread === a.id))
        throw new Error(`whooper-ask: no saved ask ${thread} in the run's asks to follow up`);
      const id = Math.max(0, ...saved.map((a) => a.id)) + 1;
      asking = {
        id,
        thread: thread === undefined ? id : Number(thread),
        question: rest[0],
        finding: null,
        quote: flag("--quote") ?? null,
        from: flag("--from") ?? null,
        status: "asking",
        started_at: new Date().toISOString(),
      };
      asks.set(runId, [...saved, asking]);
      changed([`runs/${runId}/asks/${id}.json`]);
    }
    const key = `${runId} ${asking.id}`;
    const stopped = new Promise<"stopped">((resolve) => stops.set(key, () => resolve("stopped")));
    const how = await Promise.race([Promise.resolve(options.wait?.("ask", args)).then(() => "answered" as const), stopped]);
    stops.delete(key);
    if (how === "stopped") throw new Error(`whooper-ask: ask ${asking.id} was stopped; --retry ${asking.id} asks it again`);
    const failed = options.askFails?.(asking.question, rest);
    // An answer that streamed in partway stays with the failed ask; its steps show only while it asks.
    const { steps: __, ...streamed } = asksOf(runId).find((a) => a.id === asking.id) ?? asking;
    asking = streamed;
    if (failed) {
      saveAsk(runId, { ...asking, status: "failed", error: failed });
      throw new Error(`whooper-ask: ${failed}`);
    }
    const answer = options.answer?.(asking.question, rest) ?? fakeAnswer(asking.question);
    const { partial: _, ...answered } = asking;
    const done: Ask = { ...answered, status: "answered", answer };
    saveAsk(runId, done);
    return structuredClone(done);
  }

  let chatItems = 0;
  const chatItem = () => `item-${++chatItems}`;
  /** Runs a turn of chat with text, as whooper run's host would: running until `wait` lets it go,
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
  /** whooper ask <run-id> --chat <id> ...: what AgentChat does to a chat (src/ask_chat.rs). */
  function chatAction(runId: string, id: string, rest: string[]): string {
    const chat = chatsOf(runId).find((c) => c.id === id);
    if (!chat) throw new Error(`whooper-ask: review ${runId} has no chat ${id}`);
    const state = chat.chat;
    const interrupt = () => {
      state.items.push({ kind: "ended", id: chatItem(), reason: "interrupted", error: null });
      for (const item of state.items) if ((item.kind === "approval" || item.kind === "question") && item.status === "waiting") item.status = "cancelled";
      state.status = "idle";
    };
    const [what, ...more] = rest;
    if (what === "--stop") {
      if (state.status === "idle") throw new Error(`whooper-ask: chat ${id} runs no turn`);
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
      if (text === undefined) throw new Error(`whooper-ask: chat ${id} has no queued message ${more[0]}`);
      state.queue = state.queue.filter((q) => q.id !== more[0]);
      if (state.status !== "idle") interrupt();
      startTurn(runId, chat, text);
    } else if (what !== undefined && !what.startsWith("--")) {
      if (state.status === "idle" && !state.queue.length) startTurn(runId, chat, what);
      else state.queue.push({ id: `queued-${++queuedIds}`, text: what });
    } else throw new Error("whooper-ask: usage: whooper ask <run-id> --chat <id> ...");
    changed([`chats/${id}/items.jsonl`]);
    return `chat ${id}\n`;
  }

  /** whooper approval <run-id> <request> <option> --chat <id>: answers what a chat's agent asks, once
   * Prompting Time's confirmation showed the chat, its review, and the answer; the turn then goes on
   * to its answer. */
  async function answerChat(runId: string, request: string, option: string, id: string): Promise<string> {
    const chat = chatsOf(runId).find((c) => c.id === id);
    const item = chat?.chat.items.find((i) => i.id === request);
    if (!chat || item?.kind !== "approval" || item.status !== "waiting")
      throw new CallError(`whooper approval: chat ${id} of review ${runId} waits on no request ${request}`, { stage: "preview", exit_code: 1 });
    const chosen = item.options.find((o) => o.option_id === option);
    if (!chosen) throw new CallError(`whooper approval: request ${request} has no option ${option}`, { stage: "preview", exit_code: 1 });
    const shown = { chat: chat.context, agent_asks: item.title, answer: chosen.label };
    if (!(await options.confirmApproval?.(JSON.stringify(shown, null, 2)))) throw new CallError("Nothing ran: the confirmation was cancelled.", { stage: "cancelled" });
    item.status = "answered";
    item.answer = option;
    chat.chat.status = "running";
    endTurn(runId, chat, options.answer?.(item.title, []) ?? fakeAnswer(item.title));
    return `Answered request ${request} of chat ${id}\n`;
  }

  /** whooper swarm: starts --agents agents, 4 unless it says, each an ask on its angle that answers at
   * once that nothing broke, unless `options.answer` says otherwise; prints what it started (--json). */
  async function swarm(args: string[]): Promise<SwarmStarted> {
    const refusal = options.refuse?.("swarm", args);
    if (refusal) throw new Error(refusal);
    const [runId, ...rest] = args;
    const agents = rest.includes("--agents") ? Number(rest[rest.indexOf("--agents") + 1]) : 4;
    const started: SwarmStarted = { run_id: runId, asks: [] };
    for (const angle of SWARM_ANGLES.slice(0, agents)) {
      const id = Math.max(0, ...asksOf(runId).map((a) => a.id)) + 1;
      const question = `Swarm mode: try to break this pull request. Your angle: ${angle.title}.`;
      asks.set(runId, [
        ...asksOf(runId),
        { id, thread: id, question, finding: null, status: "answered", answer: options.answer?.(question, rest) ?? `Nothing broke from the ${angle.angle} angle.`, swarm: angle },
      ]);
      changed([`runs/${runId}/asks/${id}.json`]);
      started.asks.push({ id, ...angle });
    }
    return started;
  }

  /** A run's fixes as whooper show lists them, each fix included as fix_included in src/fixes.rs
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

  /** whooper fixes: starts a fix agent, an ask labeled Fixes that runs on, and a job that says
   * fixing; prints what it started (--json). */
  async function startFixes(args: string[]): Promise<FixesStarted> {
    await options.wait?.("fixes", args);
    const refusal = options.refuse?.("fixes", args);
    if (refusal) throw new CallError(refusal);
    const [runId] = args;
    const ask = Math.max(0, ...asksOf(runId).map((a) => a.id)) + 1;
    const before = fixes.get(runId) ?? structuredClone(options.shown?.[runId]?.fixes ?? { jobs: [], comments: {} });
    const id = Math.max(0, ...before.jobs.map((j) => j.id)) + 1;
    asks.set(runId, [...asksOf(runId), { id: ask, thread: ask, question: "Fixes: make the fix for each review comment below.", finding: null, status: "asking", swarm: { angle: "fixes", title: "Fixes" } }]);
    fixes.set(runId, { ...before, jobs: [...before.jobs, { id, ask, status: "fixing", problem: null }] });
    changed([`runs/${runId}/asks/${ask}.json`, `runs/${runId}/fixes/${id}`]);
    return { run_id: runId, fixes: id, ask, comments: 1 };
  }

  /** whooper capture: starts a capture agent, an ask labeled Change capture that runs on, and a
   * capture that says capturing; prints what it started (--json). */
  async function capture(args: string[]): Promise<CaptureStarted> {
    const refusal = options.refuse?.("capture", args);
    if (refusal) throw new CallError(refusal);
    const [runId] = args;
    const ask = Math.max(0, ...asksOf(runId).map((a) => a.id)) + 1;
    const before = captures.get(runId) ?? structuredClone(show(runId).captures ?? []);
    const id = Math.max(0, ...before.map((c) => c.id)) + 1;
    const question = "Change capture: show what this change does by running it.";
    asks.set(runId, [...asksOf(runId), { id: ask, thread: ask, question, finding: null, status: "asking", swarm: { angle: "capture", title: "Change capture" } }]);
    captures.set(runId, [...before, { id, ask, status: "capturing", summary: null, frames: [], problem: null }]);
    changed([`runs/${runId}/asks/${ask}.json`, `runs/${runId}/captures/${id}`]);
    return { run_id: runId, capture: id, ask };
  }

  /** whooper rewrite-places: on the one run ID, or on each --item, says rewriting, waits for
   * options.wait, then gives each place from before does, risk, and check plain words, unless --stop
   * stopped it meanwhile; prints its line, or each run's line or refusal. */
  async function rewritePlaces(args: string[]): Promise<string | BatchResults> {
    const refusal = options.refuse?.("rewrite-places", args);
    if (refusal) throw new CallError(refusal);
    if (args.includes("--stop")) {
      const runId = args[0];
      const now = rewrites.get(runId);
      if (now?.status !== "rewriting" && now?.status !== "queued")
        throw new CallError(`whooper-rewrite-places: the rewrite is not running; it is ${now?.status ?? "unknown"}`);
      rewrites.set(runId, { status: "stopped", agent: "claude", started_at: now.started_at, ended_at: "2031-07-27T15:41:00Z" });
      changed([`runs/${runId}/places-rewrite.json`]);
      return "stopped the rewrite; the places are as they were";
    }
    const items = args[0] === "--item" ? args.filter((_, i) => i % 2 === 1) : [args[0]];
    for (const id of items) rewrites.set(id, { status: "rewriting", agent: "claude", started_at: "2031-07-27T15:40:00Z", steps: [] });
    changed(items.map((id) => `runs/${id}/places-rewrite.json`));
    await options.wait?.("rewrite-places", args);
    const results = items.map((id): { item: string; result: string } | { item: string; error: string } => {
      if (rewrites.get(id)?.status === "stopped") return { item: id, error: "whooper-rewrite-places: stopped; its places are as they were" };
      const refused = args[0] === "--item" ? options.refuse?.("rewrite-places", [id]) : null;
      if (refused) {
        rewrites.set(id, { status: "failed", error: refused });
        return { item: id, error: refused };
      }
      // A review a test's status lists without a record of its own has 3 places, which it rewrites.
      if (!records.has(id)) {
        rewrites.set(id, { status: "rewritten", agent: "claude", rewritten: 3, problems: [], line: "Rewrote 3 places in plain words." });
        return { item: id, result: "Rewrote 3 places in plain words." };
      }
      const overview = show(id).overview;
      if (!overview) {
        const error = `${id} has no overview.json Whooper can read`;
        rewrites.set(id, { status: "failed", error });
        changed([`runs/${id}/places-rewrite.json`]);
        return { item: id, error: `whooper-rewrite-places: ${error}` };
      }
      overview.places = overview.places.map((place) => {
        if (place.does !== undefined) return place;
        const { reason: _reason, context: _context, ...kept } = place;
        return { ...kept, title: `${place.title}, in plain words`, context: `What ${place.id} is for.`, does: `What the PR changes at ${place.id}.`, risk: `What could go wrong at ${place.id}.`, check: `What to check at ${place.id}?` };
      });
      rewritten.set(id, overview);
      const line = `Rewrote ${overview.places.length} places in plain words.`;
      rewrites.set(id, { status: "rewritten", agent: "claude", rewritten: overview.places.length, problems: [], line });
      changed([`runs/${id}/overview.json`, `runs/${id}/places-rewrite.json`]);
      return { item: id, result: line };
    });
    if (args[0] !== "--item") {
      const [only] = results;
      if ("error" in only) throw new CallError(only.error);
      return only.result;
    }
    return { format: 1, results };
  }

  /** whooper explain <run-id>: says explaining, waits for options.wait, then gives the review's
   * overview the retry review's explainer, unless --stop stopped it meanwhile; prints its line. */
  async function explain(args: string[]): Promise<string> {
    const refusal = options.refuse?.("explain", args);
    if (refusal) throw new CallError(refusal);
    const runId = args[0];
    if (args.includes("--stop")) {
      const now = explains.get(runId);
      if (now?.status !== "explaining") throw new CallError(`whooper-explain: the explanation is not running; it is ${now?.status ?? "unknown"}`);
      explains.set(runId, { status: "stopped", agent: "claude", started_at: now.started_at, ended_at: "2031-07-27T15:41:00Z" });
      changed([`runs/${runId}/explain.json`]);
      return "stopped the explanation; the walkthrough is as it was";
    }
    explains.set(runId, { status: "explaining", agent: "claude", started_at: "2031-07-27T15:40:00Z", steps: [] });
    changed([`runs/${runId}/explain.json`]);
    await options.wait?.("explain", args);
    if (explains.get(runId)?.status === "stopped") throw new CallError("whooper-explain: stopped; its walkthrough is as it was");
    const overview = show(runId).overview!;
    overview.explainer = fixtures.retryExplainer();
    rewritten.set(runId, overview);
    const line = "Wrote About this PR, with 2 design decisions and 3 terms.";
    explains.set(runId, { status: "explained", agent: "claude", problems: [], line });
    changed([`runs/${runId}/overview.json`, `runs/${runId}/explain.json`]);
    return line;
  }

  /** whooper explain-code <run-id> --file <path> --name <name> --lines <a>-<b>: prints a saved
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
      if (running?.status !== "explaining") throw new CallError(`whooper-explain-code: the explanation is not running; it is ${running?.status ?? "unknown"}`);
      save({ ...running, status: "stopped", steps: undefined, ended_at: "2031-07-27T15:41:00Z" });
      return "stopped the explanation; nothing was saved";
    }
    if (now?.status === "explained") return `Explained ${name} at ${head.slice(0, 7)} before; this is the saved explanation.`;
    const [start, end] = flag("--lines").split("-").map(Number);
    const base = { path, name, lines: [start, end] as [number, number], head, agent: "claude", started_at: "2031-07-27T15:40:00Z" };
    save({ ...base, status: "explaining", steps: ["Reading github.json"] });
    await options.wait?.("explain-code", args);
    if ((codeExplains.get(runId) ?? []).find((r) => r.path === path && r.name === name)?.status === "stopped") throw new CallError("whooper-explain-code: stopped; no explanation was saved");
    const explanation = options.codeExplanation?.(path, name) ?? {
      does: `Runs \`${name}\` for its caller.`,
      changed: "Retries an upload up to five times.",
      callers: [],
      questions: ["What happens after the fifth try?", "Who sees the error?"],
    };
    save({ ...base, status: "explained", explanation, ended_at: "2031-07-27T15:41:00Z" });
    return `Explained ${name} at ${head.slice(0, 7)}.`;
  }

  /** As whooper check: the round it asks for syncs, fetches, polls, and starts reviews, each step in
   * whooper-status's round.step as it reaches it, after what options.wait waits for with the step as
   * its argument, then prints what it started (options.checked). Its sync puts the merged PRs'
   * reviews in Done, as whooper-sync does. */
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

  async function run(action: string, args: string[]): Promise<unknown> {
    if (!DECLARED.has(action)) throw new Error(`Whooper declares no ${action} action.`);
    if (action === "ask") return ask(args);
    if (action === "swarm") return swarm(args);
    if (action === "capture") return capture(args);
    if (action === "fixes") return startFixes(args);
    if (action === "rewrite-places") return rewritePlaces(args);
    if (action === "explain") return explain(args);
    if (action === "explain-code") return explainCode(args);
    if (action === "check") return check();
    await options.wait?.(action, args);
    if (action === "park" || action === "done" || action === "stop" || action === "remove" || action === "retry" || action === "review-anyway" || action === "start-now" || action === "unqueue")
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
        // As whooper cleanup --pending: it ran the pending script and prints nothing.
        if (runId === "--pending") {
          tornDown.add(rest[0]);
          changed(["cleanups/pending"]);
          return "";
        }
        // As whooper cleanup: the script succeeded, so the failure is forgotten.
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
          if (!found) throw new CallError(`whooper-show: capture ${n} has no ${side} side of frame ${frame}`);
          return structuredClone(found);
        }
        if (rest[0] === "--image") {
          const n = Number(rest[1]);
          const saved = show(runId).description_images?.[n];
          if (!saved || !("type" in saved)) throw new CallError(`whooper-show: the review's description has no saved image ${n}`);
          return { data_url: fixtures.fakeImage(n), path: `${FAKE_STATE}/runs/${runId}/description/${n + 1}.${EXTENSIONS[saved.type] ?? "img"}` };
        }
        if (rest[0] === "--activity") {
          const saved = shownAsSaved(runId);
          return { run_id: runId, activity: saved.activity ?? [], setup_tail: saved.setup_tail ?? null };
        }
        return rest[0] === "--asks" ? { run_id: runId, asks: show(runId).asks, ask_queue: show(runId).ask_queue, chats: show(runId).chats ?? [] } : show(runId);
      case "details": {
        // As whooper details reads the PR now: its pending checks have passed since, and a PR read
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
        if (args.some((arg) => arg.startsWith("--print") || arg.startsWith("--expect")))
          throw new Error("submit asks to confirm first, so Prompting Time adds --print and --expect itself.");
        const preview = submitRequest(runId, rest);
        // Prompting Time shows a refusal in its confirmation, which the user can only close, and then
        // tells the page the preview's exit code and stderr.
        if ("refused" in preview) {
          refusals.push(preview.refused);
          throw new CallError(preview.stderr.trim(), { stage: "preview", exit_code: preview.refused, stderr: preview.stderr });
        }
        if (!(await options.confirmSubmit?.(preview.text))) throw new CallError("Nothing ran: the confirmation was cancelled.", { stage: "cancelled" });
        const { repo, pr } = record(runId);
        // whooper-submit claims submit.json before it posts, which Prompting Time's watch reports
        // while it posts.
        posting.add(runId);
        changed([`runs/${runId}/submit.json`]);
        try {
          await options.post?.(runId);
        } catch (e) {
          posting.delete(runId);
          changed([`runs/${runId}/submit.json`]);
          throw new CallError(`whooper-submit: posting failed; unless GitHub answered with an error, check the PR before submitting again:\n${(e as Error).message}`, {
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
        if (args.some((arg) => arg.startsWith("--print") || arg.startsWith("--expect")))
          throw new Error(`${action} asks to confirm first when it posts, so Prompting Time adds --print and --expect itself.`);
        // As whooper submit --post-only and --posted-by-hand: each acts only on a submit.json saying
        // posting that holds the pushed fixes, which whooper show gives as unposted.
        const stuck = show(runId).unposted;
        const flag = action === "post-review" ? "--post-only" : "--posted-by-hand";
        if (!stuck)
          throw new CallError(`whooper-submit: ${flag} acts on a submit that did not finish, and ${runId} has none`, {
            stage: action === "post-review" ? "preview" : "run",
            exit_code: 1,
          });
        const head = (stuck.fixes as { head?: string } | null)?.head ?? "";
        const { repo, pr } = record(runId);
        const drafted = draftsOf(runId);
        // GitHub doesn't let the user approve their own PR, so the review posts as a comment.
        const event = drafted.event === "APPROVE" && show(runId).own_pr ? "COMMENT" : drafted.event;
        const request = { commit_id: head, event, body: drafted.message };
        if (action === "post-review") {
          if (!(await options.confirmSubmit?.(JSON.stringify(request, null, 2)))) throw new CallError("Nothing ran: the confirmation was cancelled.", { stage: "cancelled" });
          const url = `https://github.com/${repo}/pull/${pr}#pullrequestreview-1`;
          unpostedEnded.set(runId, { status: "posted", request, response: { id: 1, html_url: url } });
          changed([`runs/${runId}/submit.json`]);
          return `posted the review: ${url}\n`;
        }
        unpostedEnded.set(runId, { status: "posted", request });
        changed([`runs/${runId}/submit.json`]);
        return `recorded that you posted the review of ${runId} on GitHub yourself; Whooper won't submit it again\n`;
      }
      case "review-message":
        return postedMessage(runId);
      case "edit-review-message": {
        if (args.some((arg) => arg.startsWith("--print") || arg.startsWith("--expect")))
          throw new Error("edit-review-message asks to confirm first, so Prompting Time adds --print and --expect itself.");
        // [run-id, --was, <sha>, <text>], as the page sends them.
        const [, was, text] = rest;
        if (!text.trim())
          throw new CallError("whooper review-message: nothing posted: the new message is empty, and GitHub can't add a message back to a review left without one", { stage: "preview", exit_code: 1 });
        const now = postedMessage(runId);
        if (was !== now.was)
          throw new CallError(`whooper review-message: nothing posted: the review's message changed on GitHub since you opened it, so saving would overwrite that change. It now says:\n${now.body}`, {
            stage: "preview",
            exit_code: 13,
            stderr: "",
          });
        if (!now.body.trim())
          throw new CallError(
            `whooper review-message: nothing posted: GitHub can't add a message to a review that was submitted without one. Post the text as a comment on the PR instead: whooper review-message comment ${runId} <text>`,
            { stage: "preview", exit_code: 1 },
          );
        const request = { review_id: now.review_id, url: now.url, body: text.trimEnd(), replaces: now.body };
        if (!(await options.confirmEdit?.(JSON.stringify(request, null, 2)))) throw new CallError("Nothing ran: the confirmation was cancelled.", { stage: "cancelled" });
        github.set(runId, request.body);
        messageEdits.set(runId, [...(messageEdits.get(runId) ?? []), { at: new Date().toISOString(), old: now.body, new: request.body }]);
        changed([`runs/${runId}/submit.json`]);
        return `saved the review's message on GitHub: ${now.url}\n`;
      }
      case "comment-on-pr": {
        if (args.some((arg) => arg.startsWith("--print") || arg.startsWith("--expect")))
          throw new Error("comment-on-pr asks to confirm first, so Prompting Time adds --print and --expect itself.");
        // [run-id, <text>], as the page sends them.
        const [text] = rest;
        if (!text.trim()) throw new CallError("whooper review-message comment: nothing posted: the comment is empty", { stage: "preview", exit_code: 1 });
        // Refuses, as whooper does, a run with no posted review.
        postedMessage(runId);
        const { repo, pr } = record(runId);
        const request = { repo, pr: String(pr), body: text.trimEnd() };
        if (!(await options.confirmComment?.(JSON.stringify(request, null, 2)))) throw new CallError("Nothing ran: the confirmation was cancelled.", { stage: "cancelled" });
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
        if (args.some((arg) => arg.startsWith("--print") || arg.startsWith("--expect")))
          throw new Error(`${action} asks to confirm first, so Prompting Time adds --print and --expect itself.`);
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
            throw new CallError("whooper review-decision approve: nothing posted: your review already approves the PR; withdraw takes the approval back", { stage: "preview", exit_code: 1 });
          const head = flag("--head");
          if (head && head !== now.pr_head)
            throw new CallError(`whooper review-decision approve: nothing posted: the PR's head moved since you opened it: it is now ${now.pr_head}, not ${head}. Look again at what you approve.`, {
              stage: "preview",
              exit_code: 13,
            });
          const request = { repo, pr: String(pr), replaces: now.decision, reviewed_commit: now.reviewed_commit, review: { commit_id: now.pr_head, event: "APPROVE", ...(text ? { body: text } : {}) } };
          if (!(await options.confirmDecision?.(JSON.stringify(request, null, 2)))) throw new CallError("Nothing ran: the confirmation was cancelled.", { stage: "cancelled" });
          decisionChanges.set(runId, [...changes, { at, from: now.decision, to: "APPROVE", method: "approve", review_id: posted, url: postedUrl, commit_id: now.pr_head, message: text }]);
          changed([`runs/${runId}/submit.json`]);
          return `Approved the PR on GitHub at ${now.pr_head.slice(0, 12)}: ${postedUrl}\n`;
        }
        if (now.decision !== "APPROVE")
          throw new CallError("whooper review-decision withdraw: nothing posted: your review does not approve the PR now, so there is no approval to withdraw", { stage: "preview", exit_code: 1 });
        if (!text.trim())
          throw new CallError("whooper review-decision withdraw: nothing posted: GitHub requires a message to dismiss an approval or to request changes", { stage: "preview", exit_code: 1 });
        const approval = [...(show(runId).submitted?.decision_changes ?? [])].reverse().find((c) => c.method === "approve");
        const reviewId = approval?.review_id ?? now.review_id;
        const url = approval?.url ?? now.url;
        const request = { repo, pr: String(pr), dismiss: { review_id: reviewId, url, message: text }, if_github_refuses: { commit_id: now.pr_head, event: "REQUEST_CHANGES", body: text } };
        if (!(await options.confirmDecision?.(JSON.stringify(request, null, 2)))) throw new CallError("Nothing ran: the confirmation was cancelled.", { stage: "cancelled" });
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
        return `GitHub refused to dismiss your approval (${refused}), so Whooper requested changes instead, which replaces the approval: ${postedUrl}\n`;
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
          // As whooper sync --run: what it found shows in the review from then on.
          const id = rest[0];
          const found = options.checkHead?.(id) ?? null;
          if (!found) return { run_id: id, checked: false, why: "not the newest review of its PR in the lists", entry: null };
          headFound.set(id, found);
          changed(["sync/last.json"]);
          return { run_id: id, checked: true, why: null, entry: {} };
        }
        throw new Error("The page runs whooper sync only with --run; Check now runs whooper check.");
      }
      case "queue-move": {
        // As whooper queue move: the PR goes before or after another's, or to the top or the bottom,
        // and each round's reviews stay in their round, this round's first, except that a later
        // round's review moved next to one of the running round's joins that round.
        const queue = options.status?.queued ?? [];
        const name = (q: QueuedReview) => `${q.repo}#${q.pr}`;
        const moved = queue.find((q) => name(q) === runId);
        if (!moved) throw new Error(`whooper queue move: ${runId} has no review waiting to start; whooper status lists those under queued`);
        const side = rest[0] === "--before" || rest[0] === "--after" ? rest[0].slice(2) : null;
        const other = side ? queue.find((q) => name(q) === rest[1]) : undefined;
        if (side && !other) throw new Error(`whooper queue move: ${rest[1]} has no review waiting to start, so ${runId} can't go ${side} it`);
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
        if (args.some((arg) => arg.startsWith("--print") || arg.startsWith("--expect")))
          throw new Error("answer-approval asks to confirm first, so Prompting Time adds --print and --expect itself.");
        if (rest.includes("--chat")) return answerChat(runId, rest[0], rest[1], rest[rest.indexOf("--chat") + 1]);
        // As whooper approval: Prompting Time confirms the request --print wrote, and then the review's
        // agent goes on, so the approval leaves its progress.
        const [id, option] = rest;
        const guideAt = rest.indexOf("--guide");
        const guidance = guideAt >= 0 ? rest[guideAt + 1] : undefined;
        const review = { ...fixtures.status(), ...options.status }.reviews.find((r) => r.run_id === runId);
        // Or one its fix agent waits on, which whooper show lists in its fixing job.
        const fixing = fixesShown(runId).fixes?.jobs.find((job) => job.approvals?.some((a) => a.id === id));
        const approval = review?.progress?.approvals?.find((a) => a.id === id) ?? fixing?.approvals?.find((a) => a.id === id);
        if (!approval) throw new CallError(`whooper approval: nothing answered: review ${runId} waits on no approval ${id}`, { stage: "preview", exit_code: 1 });
        const chosen = approval.options.find((o) => o.option_id === option);
        if (!chosen) throw new CallError(`whooper approval: nothing answered: approval ${id} has no option ${option}`, { stage: "preview", exit_code: 1 });
        if (guidance !== undefined && !guidance.trim())
          throw new CallError("whooper approval: nothing answered: --guide needs the text the agent gets", { stage: "preview", exit_code: 1 });
        if (guidance !== undefined && chosen.kind !== "reject_once")
          throw new CallError(`whooper approval: nothing answered: --guide answers with the option of kind reject_once, which rejects the call once, and ${option} is not it`, { stage: "preview", exit_code: 1 });
        const request = {
          review: `${review!.repo}#${review!.pr}${fixing ? " fix agent" : ""}`,
          run_id: runId,
          agent_asks: approval.title,
          detail: approval.detail,
          answer: chosen.label,
          option_id: option,
          kind: chosen.kind,
          ...(guidance === undefined ? {} : { guidance }),
        };
        if (!(await options.confirmApproval?.(JSON.stringify(request, null, 2)))) throw new CallError("Nothing ran: the confirmation was cancelled.", { stage: "cancelled" });
        if (fixing) {
          const given = fixesShown(runId).fixes!;
          const jobs = given.jobs.map((job) => (job.id === fixing.id ? { ...job, approvals: job.approvals!.filter((a) => a.id !== id) } : job));
          fixes.set(runId, { ...given, jobs });
          changed([`runs/${runId}/fixes/${fixing.id}`]);
        } else {
          const answered = { ...review!, progress: { ...review!.progress!, approvals: review!.progress!.approvals!.filter((a) => a.id !== id) } };
          options.status = { ...options.status, reviews: options.status!.reviews!.map((r) => (r.run_id === runId ? answered : r)) };
          changed([`runs/${runId}/approvals`]);
        }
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

  /** whooper review-message show: the posted review's message as the fake GitHub has it, which starts
   * as the one submit.json says Whooper last set, or its refusal of a run with no posted review. */
  function postedMessage(runId: string): PostedMessage {
    const submittedNow = show(runId).submitted;
    if (submittedNow?.status !== "posted" || submittedNow.response?.id == null)
      throw new CallError(`whooper review-message: nothing was posted from ${runId}: it has no submit.json; submit the review first`, { stage: "run", exit_code: 1 });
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
      // A stand-in for the SHA-256 whooper prints; the page only hands it back.
      was: `sha-of:${body}`,
      edits: structuredClone(submittedNow.message_edits ?? []),
    };
  }

  /** whooper review-decision show: the posted review's decision as submit.json and the changes since
   * have it, and the PR's head as prHead says, or the refusal of a run with no posted review. */
  function reviewDecision(runId: string): ReviewDecision {
    const submittedNow = show(runId).submitted;
    if (submittedNow?.status !== "posted" || submittedNow.response?.id == null)
      throw new CallError(`whooper review-decision: nothing was posted from ${runId}: it has no submit.json; submit the review first`, { stage: "run", exit_code: 1 });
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
    received,
    refusals,
    /** Changes the message of run runId's posted review on the fake GitHub, as the user would on
     * github.com, which says nothing to the page. */
    editOnGithub(runId: string, body: string) {
      github.set(runId, body);
    },
    limited,
    opened,
    openedFiles,
    /** Writes the answer so far of ask `id` of run `runId`, as whooper ask rewrites
     * asks/<id>.partial.md while Claude writes the answer, and says that file changed. */
    streamAsk(runId: string, id: number, partial: string) {
      asks.set(runId, asksOf(runId).map((a) => (a.id === id ? { ...a, partial } : a)));
      changed([`runs/${runId}/asks/${id}.partial.md`]);
    },
    /** Says files in Whooper's state folder changed, as Prompting Time's watch does when a command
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
    /** Writes what ask `id` of run `runId` did so far, as whooper ask rewrites asks/<id>.steps.txt
     * while Claude calls tools, and says that file changed. */
    stepAsk(runId: string, id: number, steps: string[]) {
      asks.set(runId, asksOf(runId).map((a) => (a.id === id ? { ...a, steps } : a)));
      changed([`runs/${runId}/asks/${id}.steps.txt`]);
    },
    /** Writes what the rewrite of run `runId`'s places did so far, as whooper rewrite-places rewrites
     * places-rewrite.steps.txt while Claude calls tools, and says that file changed. */
    stepRewrite(runId: string, steps: string[]) {
      const now = rewrites.get(runId);
      if (now) rewrites.set(runId, { ...now, steps });
      changed([`runs/${runId}/places-rewrite.steps.txt`]);
    },
    /** Writes what whooper explain on run `runId` did so far, as it rewrites explain.steps.txt while
     * Claude calls tools, and says that file changed. */
    stepExplain(runId: string, steps: string[]) {
      const now = explains.get(runId);
      if (now) explains.set(runId, { ...now, steps });
      changed([`runs/${runId}/explain.steps.txt`]);
    },
    /** How many times the page asked Prompting Time to start whooper-run. */
    starts: () => received.filter((m) => m.type === "start").length,
    /** The calls of action the page made, each with its arguments. */
    calls: (action: string) => received.flatMap((m) => (m.type === "call" && m.action === action ? [m.args] : [])),
    /** Takes one message from the page. One that does not fit the protocol is dropped, as Prompting Time drops it. */
    receive(data: unknown) {
      const message = readPageMessage(data);
      if (!message) return;
      received.push(message);
      if (message.type === "ready") {
        if (options.theme) post({ type: "theme", mode: options.theme });
        if (options.openOnReady) post({ type: "open", route: options.openOnReady });
        return;
      }
      if (message.type === "open_url") {
        try {
          const url = allowedUrl(message.url);
          opened.push(url);
          options.openUrl?.(url);
          post({ type: "result", reply_to: message.id, json: null });
        } catch (error) {
          post({ type: "error", reply_to: message.id, message: (error as Error).message });
        }
        return;
      }
      if (message.type === "start") {
        const refusal = options.start?.() ?? null;
        post(refusal === null ? { type: "result", reply_to: message.id, json: null } : { type: "error", reply_to: message.id, message: refusal });
        return;
      }
      if (message.type === "open_file") {
        if (options.openFile === "unanswered") return;
        try {
          openedFiles.push(allowedFile(message.path));
          post({ type: "result", reply_to: message.id, json: null });
        } catch (error) {
          post({ type: "error", reply_to: message.id, message: (error as Error).message });
        }
        return;
      }
      // Prompting Time's limits on a call, in its words: so many arguments, so long, or so many calls at once.
      const refusal = callArgsRefusal(message.args);
      if (refusal) {
        limited.push(refusal);
        post({ type: "error", reply_to: message.id, message: refusal });
        return;
      }
      if (inFlight >= MAX_CALLS_IN_FLIGHT) {
        const busy = `Prompting Time runs at most ${MAX_CALLS_IN_FLIGHT} of a page's calls at once; call again when one ends.`;
        limited.push(busy);
        post({ type: "error", reply_to: message.id, message: busy });
        return;
      }
      inFlight += 1;
      mostInFlight = Math.max(mostInFlight, inFlight);
      run(message.action, message.args)
        .then(
          (json) => post({ type: "result", reply_to: message.id, json }),
          (error: Error) =>
            post({ type: "error", reply_to: message.id, message: error.message, ...(error instanceof CallError ? error.failure : {}) }),
        )
        .finally(() => {
          inFlight -= 1;
        });
    },
    /** Opens a route, as when the user opens a row or Command-J in Prompting Time. */
    open: (route: string) => post({ type: "open", route }),
    /** Says files changed, as Prompting Time's watch does, such as after a whooper-show's files changed. */
    changed: (files: string[] | null) => post({ type: "changed", files }),
    /** Replaces top-level fields of what status prints, as Whooper's state changes on its own, such as
     * a queued review that starts, and says round.json changed. */
    setStatus(fields: Partial<WhooperStatus>) {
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
    /** Runs one of the manifest's actions as Whooper from a terminal would, past the page, such as a
     * park, which then says which files changed. */
    fromTerminal: (action: string, args: string[]) => run(action, args),
    /** Saves ask `id` answered, as a whooper ask the page started before it went away and came back
     * does when its answer comes, and says the ask's file changed. */
    answerFromElsewhere(runId: string, id: number, answer: string) {
      const ask = asksOf(runId).find((a) => a.id === id)!;
      saveAsk(runId, { ...ask, status: "answered", answer });
    },
    /** Changes the run's drafts as whooper-draft from a terminal would, and says drafts.json changed. */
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
