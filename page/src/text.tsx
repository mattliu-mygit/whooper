import { createSignal, For, Show } from "solid-js";
import manifest from "../../prompting-time-plugin.json";
import type { Finding, Verdict } from "./protocol";

/** The page's name for Whooper in its sentences, from one place: the manifest's title. */
export const TITLE = manifest.title;

/** The Conventional Comments word for a finding's kind, as whooper-submit labels a comment without one. */
export function kindLabel(kind: Finding["kind"]): string {
  return { caller_visible_bug: "issue", ci_failure: "issue", nit: "nit", question: "question", other: "suggestion", comment: "comment" }[kind];
}

export function verdictText(verdict: Verdict): string {
  return verdict === "approve_once_ci_passes" ? "approve once CI passes" : "look first";
}

/** A commit as the review header shows it: its first 7 characters. */
export function shortSha(sha: string | null): string | null {
  return sha ? sha.slice(0, 7) : null;
}

/** A time from Whooper as the page shows it: "3:12 PM" today, "Nov 24" this year, "Nov 24, 2025" before. */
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

/** "36 reviews waiting", "1 review waiting", or "no reviews waiting". */
export function waitingText(count: number): string {
  return count === 0 ? "no reviews waiting" : `${count} ${count === 1 ? "review" : "reviews"} waiting`;
}

/** A PR's size as a list row says it, "+78 −1 · 2 files", or null when Whooper gave none. */
export function sizeWords(pr: { additions?: number | null; deletions?: number | null; changed_files?: number | null }): string | null {
  if (typeof pr.additions !== "number" || typeof pr.deletions !== "number") return null;
  const lines = `+${pr.additions} −${pr.deletions}`;
  return typeof pr.changed_files === "number" ? `${lines} · ${plural(pr.changed_files, "file")}` : lines;
}

/** "1 file" or "2 files". */
export const plural = (count: number, word: string) => `${count} ${word}${count === 1 ? "" : "s"}`;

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

/** Text with `code` spans, as a review writes identifiers in its overview. */
export function Inline(props: { text: string }) {
  const parts = () => props.text.split("`").map((text, index) => ({ text, code: index % 2 === 1 }));
  return <For each={parts()}>{(part) => (part.code ? <code class="walk-code">{part.text}</code> : part.text)}</For>;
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

/** What the user submitted: "approved at 3:12 PM" or "commented on Nov 24". */
export const submittedText = (submitted: { event: "APPROVE" | "COMMENT"; at: string }, now = new Date()) =>
  `${submitted.event === "APPROVE" ? "approved" : "commented"} ${whenText(submitted.at, now)}`;

/** The kinds of finding other than a nit, in the order the reasons name them, with the words for one and for several. */
const CONCERNS: ReadonlyArray<readonly [kind: Finding["kind"], one: string, several: string]> = [
  ["caller_visible_bug", "a bug", "bugs"],
  ["ci_failure", "a CI failure", "CI failures"],
  ["question", "a question", "questions"],
  ["other", "a suggestion", "suggestions"],
];

/**
 * Why Whooper judges a review that says approve once CI passes not safe to approve, as whooper-submit
 * does: the review skipped the change, so it didn't read the whole change, or it found more than
 * nits. A run with a nit and a question "has a question"; one with two questions and a bug "has a bug
 * and 2 questions".
 */
export function unsafeReasons(skipped: boolean, kinds: readonly Finding["kind"][]): string {
  const reasons = skipped ? ["didn't read the whole change"] : [];
  const words = CONCERNS.flatMap(([kind, one, several]) => {
    const count = kinds.filter((item) => item === kind).length;
    return count === 0 ? [] : [count === 1 ? one : `${count} ${several}`];
  });
  if (words.length > 0) reasons.push(`has ${series(words)}`);
  return reasons.length > 0 ? reasons.join(", ") : "not safe to approve";
}
