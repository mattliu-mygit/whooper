import { createContext, createMemo, createSignal, For, Show, useContext } from "solid-js";
import manifest from "../../prompting-time-plugin.json";
import type { Decision, Finding, Progress, ReviewScope, StatusReview, Verdict } from "./protocol";

/** The page's name for Wooper in its sentences, from one place: the manifest's title. */
export const TITLE = manifest.title;

/** The Conventional Comments word for a finding's kind, as wooper-submit labels a comment without one. */
export function kindLabel(kind: Finding["kind"]): string {
  return { caller_visible_bug: "issue", ci_failure: "issue", nit: "nit", question: "question", evidence: "evidence", other: "suggestion", comment: "comment", dropped: "suggestion" }[kind];
}

/** The Conventional Comments label that opens a comment, such as question for "**question:** Why?",
 * lowercased, with nitpick read as nit, as label_of in src/submit.rs reads it; null for a comment that
 * opens with none. */
export function commentLabel(text: string): string | null {
  const label = /^\*\*([A-Za-z]+)(?: \([^)]*\))?:\*\*/.exec(text.trim())?.[1].toLowerCase() ?? null;
  return label === "nitpick" ? "nit" : label;
}

export function verdictText(verdict: Verdict): string {
  return verdict === "approve_once_ci_passes" ? "approve once CI passes" : "look first";
}

/** The AI CLIs by the names wooper records them by, as the settings name them. */
const AI_NAMES: Record<string, string> = { claude: "Claude Code", devin: "Devin", codex: "Codex CLI" };

/** The AIs an Ask conversation can run on, as eevee-chat names them, for its picker. */
export const ASK_AIS = (["claude", "codex", "devin"] as const).map((id) => ({ id, label: AI_NAMES[id] }));

/** The name of AI `name`, such as "Codex CLI" for codex. */
export const aiName = (name: string) => AI_NAMES[name] ?? name;

/** "AI: Codex CLI", the small label that says which AI ran a review or answers an ask; null for a
 * record from before Wooper saved its AI. */
export function aiLabel(name: string | null | undefined): string | null {
  return name ? `AI: ${aiName(name)}` : null;
}

/** What a review that builds on an earlier one read, as its header says: "Reviewed what changed since
 * abc1234", or "Full review: the reviewed head is gone"; null for a review with no earlier one to build
 * on, or no scope. */
export function scopeWords(scope: ReviewScope | null | undefined): string | null {
  if (!scope?.since_head) return null;
  return scope.incremental ? `Reviewed what changed since ${shortSha(scope.since_head)}` : `Full review: ${scope.reason}`;
}

/** A commit as the review header shows it: its first 7 characters. */
export function shortSha(sha: string | null): string | null {
  return sha ? sha.slice(0, 7) : null;
}

/** A time from Wooper as the page shows it: "3:12 PM" today, "Nov 24" this year, "Nov 24, 2025" before. */
export function shortDate(iso: string, now = new Date()): string {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return iso;
  if (date.toDateString() === now.toDateString()) return date.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
  return date.toLocaleDateString([], {
    month: "short",
    day: "numeric",
    ...(date.getFullYear() === now.getFullYear() ? {} : { year: "numeric" }),
  });
}

/** How long ago iso was, as the header's last sync says it: just now, 3 min ago, 2 h ago, or on Jul 26. */
export function ago(iso: string, now = new Date()): string {
  const minutes = Math.floor((now.getTime() - Date.parse(iso)) / 60_000);
  if (minutes < 1) return "just now";
  if (minutes < 60) return `${minutes} min ago`;
  if (minutes < 24 * 60) return `${Math.floor(minutes / 60)} h ago`;
  return `on ${shortDate(iso, now)}`;
}

/** How often a running review's or ask's progress line counts on. */
export const PROGRESS_TICK_MS = 5_000;

/** A span as a progress line counts it: "20 s", "12 min", "1 h 5 min". */
export function spanWords(ms: number): string {
  const seconds = Math.max(0, Math.floor(ms / 1000));
  if (seconds < 60) return `${seconds} s`;
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return `${minutes} min`;
  return `${Math.floor(minutes / 60)} h ${minutes % 60} min`;
}

/** What a running review's or ask's progress says now (Progress): "Agent · 12 min · last activity
 * 20 s ago", and the step's last line of output when Wooper reads one, as a setup's on a provider;
 * once it stalled, "No progress for 12 min · waiting on git fetch --quiet origin", or with that line,
 * "No progress for 12 min · setup: Frontend: bun install", or for a step that waits on the provider's
 * own process, its step and the provider, "No progress for 12 min · test-gaps on coreweave", as
 * src/watch.rs's words say it; while the
 * Mac is offline meanwhile, "Offline · will retry when back". */
export function progressWords(progress: Progress, now: number): string {
  const approval = progress.approvals?.[0];
  if (approval) return `Waiting on your approval · ${approval.title} · ${spanWords(now - Date.parse(approval.asked_at))}`;
  if (progress.offline) return "Offline · will retry when back";
  const quiet = now - Date.parse(progress.last_activity_at);
  if (progress.stalled_since) {
    const minutes = Math.max(Math.floor(quiet / 60_000), Math.floor(progress.stall_minutes));
    const last = progress.last_output
      ? ` · ${progress.phase}: ${progress.last_output}`
      : progress.provider
        ? ` · ${progress.phase} on ${progress.provider}`
        : progress.command
          ? ` · waiting on ${progress.command}`
          : "";
    return `No progress for ${minutes} min${last}`;
  }
  const output = progress.last_output ? ` · ${progress.last_output}` : "";
  return `${progress.label} · ${spanWords(now - Date.parse(progress.phase_started_at))} · last activity ${spanWords(quiet)} ago${output}`;
}

/** The newest time the watchdog started an agent again, and why: "Connection dropped · restarted at
 * 3:42 PM"; null before any. */
export function recoveryWords(progress: Progress, verb = "restarted"): string | null {
  const last = progress.recoveries.at(-1);
  return last ? `${last.why} · ${verb} at ${shortDate(last.at)}` : null;
}

/** "36 reviews waiting", "1 review waiting", or "no reviews waiting". */
export function waitingText(count: number): string {
  return count === 0 ? "no reviews waiting" : `${count} ${count === 1 ? "review" : "reviews"} waiting`;
}

/** What a review reviewed, as a row's details line names it, by the repo's short name: its PR,
 * "widgets#123", or for local work, which has no PR, its repo and whether it took in uncommitted
 * changes, "widgets · uncommitted changes"; the row's title names the branch. */
export function reviewedRef(review: Pick<StatusReview, "repo" | "pr" | "local">): string {
  const name = review.repo?.split("/").pop() ?? "";
  if (review.local) return [name || "local work", review.local.snapshot ? "uncommitted changes" : null].filter(Boolean).join(" · ");
  return `${name}#${review.pr}`;
}

/** A path as the page shows it, with the home folder as ~, "~/code/widgets" for /Users/sam/code/widgets
 * when home is /Users/sam; a path outside it, or any path without a home, as it is. */
export function homePath(path: string, home: string | null | undefined): string {
  const top = home?.replace(/\/+$/, "");
  if (!top) return path;
  return path === top || path.startsWith(`${top}/`) ? `~${path.slice(top.length)}` : path;
}

/** A PR's size as a list row says it, "+78 −1 · 2 files", or null when Wooper gave none. */
export function sizeWords(pr: { additions?: number | null; deletions?: number | null; changed_files?: number | null }): string | null {
  if (typeof pr.additions !== "number" || typeof pr.deletions !== "number") return null;
  const lines = `+${pr.additions} −${pr.deletions}`;
  return typeof pr.changed_files === "number" ? `${lines} · ${plural(pr.changed_files, "file")}` : lines;
}

/** "1 file" or "2 files". */
export const plural = (count: number, word: string) => `${count} ${word}${count === 1 ? "" : "s"}`;

/** "1 draft still applies", "8 drafts still apply": the drafts a re-review carried in from the PR's
 * earlier reviews that still apply, as wooper status counts them in carried_drafts. */
export const draftsApply = (carried: number) => (carried === 1 ? "1 draft still applies" : `${carried} drafts still apply`);

/** A review's comments in words, as src/status.rs's findings_words says them in its row: the draft
 * comments it found, "2 draft comments"; or, with drafts carried in from earlier reviews that still
 * apply, those beside the new findings, "0 new findings · 8 drafts still apply", so a re-review that
 * found nothing new doesn't read as one with nothing to post. */
export const commentsWords = (findings: number, carried: number) =>
  carried > 0 ? `${plural(findings, "new finding")} · ${draftsApply(carried)}` : plural(findings, "draft comment");

/** How a row words a review the user queued, from how it starts, as Wooper's status does
 * (start_words): "Rerun starting…", "Rerun queued · starts next", "Rerun queued · 2 ahead", "Rerun
 * queued · Wooper is paused", or "Rerun queued · Wooper isn't running", with word in place of Rerun. */
export function startWords(word: string, start: "starting" | "waits" | "paused" | "stopped", ahead = 0): string {
  if (start === "waits") return `${word} queued · ${ahead > 0 ? `${ahead} ahead` : "starts next"}`;
  if (start === "paused") return `${word} queued · Wooper is paused`;
  if (start === "stopped") return `${word} queued · Wooper isn't running`;
  return `${word} starting…`;
}

/** How a review the user queued starts, as wooper rerun's line for it says: "started …", or "queued
 * …" with why it waits: Wooper is paused, wooper run is not running, or for a free slot. */
export type Started = "started" | "paused" | "stopped" | "queued";

export function startOf(printed: string): Started {
  if (/^(unmarked \S+ as removed, and )?started /.test(printed)) return "started";
  if (printed.includes("Wooper is paused")) return "paused";
  if (printed.includes("wooper run is not running")) return "stopped";
  return "queued";
}

/** What the page says once the user queued reviews, given how each starts, with noun, "rerun", "full
 * review", or "review", and for one review, `what`, its quoted title: "Started 2 reruns.", "Queued 2
 * reruns; they start as slots free.", "Queued a rerun of “Title”; Wooper is paused, and Resume starts
 * it.", or both sentences when some started and some wait. */
export function startedText(starts: readonly Started[], noun: string, what?: string): string {
  const counted = (count: number) => (count === 1 ? `${/^[aeiou]/.test(noun) ? "an" : "a"} ${noun}${starts.length === 1 && what ? ` of ${what}` : ""}` : plural(count, noun));
  const started = starts.filter((start) => start === "started").length;
  const waiting = starts.length - started;
  const sentences: string[] = [];
  if (started > 0) sentences.push(`Started ${counted(started)}.`);
  if (waiting > 0) {
    const one = waiting === 1;
    const why = starts.includes("paused")
      ? `Wooper is paused, and Resume starts ${one ? "it" : "them"}`
      : starts.includes("stopped")
        ? `Wooper isn't running, and starts ${one ? "it" : "them"} once it runs`
        : one
          ? "it starts as a slot frees"
          : "they start as slots free";
    sentences.push(`Queued ${counted(waiting)}; ${why}.`);
  }
  return sentences.join(" ");
}

/** "a", "a and b", "a, b, and c"; or "a or b" with "or" for `joiner`. */
export const series = (items: readonly string[], joiner = "and") =>
  items.length > 2 ? `${items.slice(0, -1).join(", ")}, ${joiner} ${items.at(-1)}` : items.join(` ${joiner} `);

/** Words in a sentence, "a, b, and c", the names among them in code type. */
export function Series(props: { items: ReadonlyArray<{ text: string; code: boolean }> }) {
  const parts = () =>
    props.items.flatMap((item, index) => [
      ...(index === 0 ? [] : [{ text: index < props.items.length - 1 ? ", " : props.items.length > 2 ? ", and " : " and ", code: false }]),
      item,
    ]);
  return <For each={parts()}>{(part) => (part.code ? <code class="walk-code">{part.text}</code> : part.text)}</For>;
}

/** A term of the review's glossary, which About this PR defines. */
export interface GlossaryTerm {
  term: string;
  definition: string;
}

/** The glossary whose terms Inline marks in the text it shows; none outside a walkthrough. */
const Glossary = createContext<() => readonly GlossaryTerm[]>(() => []);
export const GlossaryProvider = Glossary;

const escaped = (text: string) => text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

/** A matcher of each term as a whole word, with a plural s or es after it, longest first, so "saved
 * view" wins over "view"; null for no terms. It ignores case, which textParts checks. */
export function termMatcher(terms: readonly GlossaryTerm[]): RegExp | null {
  const words = terms.map((t) => t.term.trim()).filter(Boolean).sort((a, b) => b.length - a.length);
  if (words.length === 0) return null;
  return new RegExp(`(?<![\\p{L}\\p{N}_])(?:${words.map(escaped).join("|")})(?:e?s)?(?![\\p{L}\\p{N}_])`, "giu");
}

export type TextPart = { text: string; code?: boolean; term?: GlossaryTerm };

/**
 * text split into its `code` spans and the rest, with the first use of each glossary term in the rest
 * marked: in "Saved views keep `filters`. A saved view...", with saved view a term, only "Saved views"
 * is marked, so a paragraph that uses a term five times shows one mark. A term in lower case matches
 * in any case; one with a capital, such as Case, only as written.
 */
export function textParts(text: string, terms: readonly GlossaryTerm[]): TextPart[] {
  const matcher = termMatcher(terms);
  const marked = new Set<GlossaryTerm>();
  // A term with a capital, such as Case, matches only as written, so "in this case" is no use of it.
  const find = (word: string) =>
    terms.find((t) => {
      const base = t.term.trim();
      const exact = base !== base.toLowerCase();
      const [w, b] = exact ? [word, base] : [word.toLowerCase(), base.toLowerCase()];
      return w === b || w === `${b}s` || w === `${b}es`;
    });
  return text.split("`").flatMap((piece, index): TextPart[] => {
    if (index % 2 === 1) return [{ text: piece, code: true }];
    if (!matcher) return [{ text: piece }];
    const parts: TextPart[] = [];
    let at = 0;
    for (const match of piece.matchAll(matcher)) {
      const term = find(match[0]);
      if (!term || marked.has(term)) continue;
      marked.add(term);
      parts.push({ text: piece.slice(at, match.index) }, { text: match[0], term });
      at = match.index + match[0].length;
    }
    parts.push({ text: piece.slice(at) });
    return parts.filter((part) => part.text !== "" || part.term);
  });
}

/** A glossary term in running text, with a dotted line under it: a click, a tap, Enter, or Space
 * shows its definition after it, and again hides it. It stays text, not a button, so selecting a
 * sentence to ask about it keeps the word. */
function Term(props: { text: string; term: GlossaryTerm }) {
  const [open, setOpen] = createSignal(false);
  return (
    <>
      <span
        class="walk-term"
        role="button"
        tabindex="0"
        aria-expanded={open() ? "true" : "false"}
        title={open() ? undefined : props.term.definition}
        onClick={() => setOpen(!open())}
        onKeyDown={(event) => {
          if (event.key !== "Enter" && event.key !== " ") return;
          event.preventDefault();
          setOpen(!open());
        }}
      >
        {props.text}
      </span>
      <Show when={open()}>
        <span class="walk-term-definition" role="note"><span class="pt-visually-hidden">{props.term.term}: </span>{props.term.definition}</span>
      </Show>
    </>
  );
}

/** Text with `code` spans, as a review writes identifiers in its overview, and in a walkthrough the
 * first use of each glossary term marked, which shows its definition when clicked. */
export function Inline(props: { text: string }) {
  const terms = useContext(Glossary);
  const parts = createMemo(() => textParts(props.text, terms()));
  return (
    <For each={parts()}>
      {(part) => (part.code ? <code class="walk-code">{part.text}</code> : part.term ? <Term text={part.text} term={part.term} /> : part.text)}
    </For>
  );
}

/** Words a period ends that do not end a sentence, as "such as" is often written. */
const NOT_ENDS = new Set(["e.g", "i.e", "vs", "cf"]);

/**
 * text's first sentence and the rest: the first sentence ends at a ".", "?", or "!", with any closing
 * quote or bracket, outside `code`, followed by a space and a letter, a digit, "`", or a quote, so
 * "7.17.0", "main.tf", and "e.g. this" stay inside it. The rest is "" when text is one sentence.
 */
export function firstSentence(text: string): [string, string] {
  let code = false;
  for (let i = 0; i < text.length; i += 1) {
    const char = text[i];
    if (char === "`") code = !code;
    if (code || !".?!".includes(char)) continue;
    let end = i + 1;
    while (end < text.length && "\"'”’)]".includes(text[end])) end += 1;
    const space = text.slice(end).match(/^\s+/);
    if (!space) continue;
    const next = text[end + space[0].length];
    if (next === undefined || !/[\p{L}\d`"'“‘]/u.test(next)) continue;
    if (char === "." && NOT_ENDS.has(text.slice(0, i).split(/\s/).at(-1)!.replace(/^[("'[“‘]+/, "").toLowerCase())) continue;
    return [text.slice(0, end), text.slice(end + space[0].length)];
  }
  return [text.trim(), ""];
}

/** Text with `code` spans, its first sentence shown and the rest behind a more button, as a place to look's reason shows. */
export function FirstSentence(props: { text: string }) {
  const [open, setOpen] = createSignal(false);
  const parts = () => firstSentence(props.text);
  return (
    <>
      <Inline text={parts()[0]} />
      <Show when={parts()[1]}>
        {(rest) => (
          <>
            <Show when={open()}> <Inline text={rest()} /></Show>{" "}
            <button type="button" class="walk-link walk-more" aria-expanded={open() ? "true" : "false"} onClick={() => setOpen(!open())}>
              {open() ? "less" : "more"}
            </button>
          </>
        )}
      </Show>
    </>
  );
}

/** "at 3:12 PM" today, "on Nov 24" before. */
export const whenText = (iso: string, now = new Date()) => `${shortDate(iso, now).includes(":") ? "at" : "on"} ${shortDate(iso, now)}`;

/** The user's decision on GitHub as a row words it, as wooper status does. */
const DECIDED: Record<Decision, string> = {
  APPROVE: "approved",
  COMMENT: "commented",
  REQUEST_CHANGES: "requested changes",
  DISMISSED: "withdrew approval",
};

/** What the user submitted, as it stands now: "approved at 3:12 PM", "commented on Nov 24", or after a
 * change from Wooper, "withdrew approval at 4:05 PM". */
export const submittedText = (submitted: { event: Decision; at: string }, now = new Date()) => `${DECIDED[submitted.event] ?? "commented"} ${whenText(submitted.at, now)}`;

/** The kinds of finding other than a nit, in the order the reasons name them, with the words for one and for several. */
const CONCERNS: ReadonlyArray<readonly [kind: Finding["kind"], one: string, several: string]> = [
  ["caller_visible_bug", "a bug", "bugs"],
  ["ci_failure", "a CI failure", "CI failures"],
  ["question", "a question", "questions"],
  ["evidence", "a request for evidence", "requests for evidence"],
  ["other", "a suggestion", "suggestions"],
];

/**
 * Why Wooper judges a review that says approve once CI passes not safe to approve, as wooper-submit
 * does: the review skipped the change, so it didn't read the whole change, or it found more than
 * nits. A run with a nit and a question "has a question"; one with two questions and a bug "has a bug
 * and 2 questions".
 */
export function unsafeReasons(skipped: boolean, kinds: readonly Finding["kind"][]): string {
  const reasons = skipped ? ["didn't read the whole change"] : [];
  const words = concernWords(kinds);
  if (words) reasons.push(`has ${words}`);
  return reasons.length > 0 ? reasons.join(", ") : "not safe to approve";
}

/** Whether a finding of this kind argues against approving, as every kind but a nit does. */
export const isConcern = (kind: Finding["kind"]) => CONCERNS.some(([concern]) => concern === kind);

/** The findings other than nits, counted by kind: "a bug and 2 questions", or "" for none. */
export function concernWords(kinds: readonly Finding["kind"][]): string {
  const words = CONCERNS.flatMap(([kind, one, several]) => {
    const count = kinds.filter((item) => item === kind).length;
    return count === 0 ? [] : [count === 1 ? one : `${count} ${several}`];
  });
  return series(words);
}

/** A line of three or more box-drawing dashes, alone or in a code span, with a label or none, such as
 * "`★ Insight ─────`" and "`─────`", the lines Claude Code's explanatory output style frames an
 * insight with. */
const DASH_LINE = /^\s*`?\s*[─━═]*\s*([^─━═`]*?)\s*[─━═]{3,}\s*`?\s*$/;
/** The start of a fenced code block: up to three spaces, then three or more backticks or tildes. */
const FENCE = /^ {0,3}(`{3,}|~{3,})/;

/** An agent's answer as the page draws it in Markdown: a line of box-drawing dashes outside code
 * blocks becomes a thematic break (---), which app.css draws as a thin rule, with its label, such as
 * "★ Insight", in bold below it. Drawn as written, such a line is a code span wider than the Ask
 * panel, which wraps onto a second line like a broken underline. */
export function answerMarkdown(text: string): string {
  const out: string[] = [];
  let fence: string | null = null;
  for (const line of text.split("\n")) {
    if (fence !== null) {
      // A fence closes on a line of at least as many of its own characters, and nothing else.
      if (new RegExp(`^ {0,3}${fence[0] === "`" ? "`" : "~"}{${fence.length},}\\s*$`).test(line)) fence = null;
      out.push(line);
      continue;
    }
    const opened = FENCE.exec(line);
    if (opened) {
      fence = opened[1];
      out.push(line);
      continue;
    }
    const dashes = DASH_LINE.exec(line);
    if (!dashes) {
      out.push(line);
      continue;
    }
    // Blank lines around the rule keep it from turning the line above into a heading.
    out.push("", "---", "");
    if (dashes[1]) out.push(`**${dashes[1]}**`, "");
  }
  return out.join("\n");
}
