import { readPatch, showsLine, type PatchFile } from "../patch";

/*
 * PROTOTYPE: where each draft from an Ask answer goes, and the checks that keep it postable. The
 * drafting follow-up (draftQuestion in answerDrafts.tsx) asks the agent for its drafts as a list of
 * Markdown sections, each headed by its place:
 *
 *   ### src/retry.rs:7
 *   **issue:** Nothing caps this delay…
 *
 *   ### Review message
 *   Approving once the cap lands…
 *
 * The page reads them here and checks each line against the review's patch, since GitHub takes an
 * inline comment only on a line inside one of the diff's hunks.
 */

/** Where a draft goes: under a line of the diff, or in the review's message. */
export type Place = { kind: "line"; path: string; side: "LEFT" | "RIGHT"; line: number } | { kind: "message" };

export const MESSAGE: Place = { kind: "message" };

/** One draft as the agent wrote it, before the page checks its place. */
export interface RawDraft {
  /** As the heading said it, such as "src/retry.rs:7"; null for the review message. */
  at: { path: string; side: "LEFT" | "RIGHT"; line: number } | null;
  text: string;
}

/** A draft whose place the page checked: the place it goes, and why it moved from the place the
 * agent named, or null when it didn't. */
export interface CheckedDraft {
  place: Place;
  text: string;
  note: string | null;
}

/** How far, in lines, a cited line may sit from the diff's nearest line and still move there. A line
 * further off is about code the PR doesn't change, so its draft goes in the review's message. */
export const SNAP_LINES = 5;

const HEADING = /^#{2,4}\s+(.+?)\s*$/;
const AT = /^`?(.+?):(\d+)`?( \(a removed line\))?$/;

/** The drafts in the agent's reply, in order. A reply with no place headings is one draft for the
 * review's message, so a reply that ignored the format still shows. */
export function parseDrafts(reply: string): RawDraft[] {
  const drafts: RawDraft[] = [];
  let current: RawDraft | null = null;
  let lines: string[] = [];
  const close = () => {
    if (current) drafts.push({ ...current, text: lines.join("\n").trim() });
    lines = [];
  };
  for (const line of reply.split("\n")) {
    const heading = HEADING.exec(line);
    const at = heading ? heading[1].replace(/^(On|In)\s+/i, "") : null;
    const isMessage = at !== null && /^(the )?review('s)? message$/i.test(at);
    const cited = at !== null && !isMessage ? AT.exec(at) : null;
    if (isMessage || cited) {
      close();
      current = { at: cited ? { path: cited[1], line: Number(cited[2]), side: cited[3] ? "LEFT" : "RIGHT" } : null, text: "" };
      continue;
    }
    lines.push(line);
  }
  close();
  if (drafts.length === 0) return reply.trim() ? [{ at: null, text: reply.trim() }] : [];
  return drafts.filter((draft) => draft.text !== "");
}

/** "retry.rs:7", or with " (a removed line)" for a line of the old file. */
export function placeName(place: Place, full = false): string {
  if (place.kind === "message") return "Review message";
  const path = full ? place.path : place.path.split("/").at(-1);
  return `${path}:${place.line}${place.side === "LEFT" ? " (a removed line)" : ""}`;
}

export const samePlace = (a: Place, b: Place) =>
  a.kind === "message" ? b.kind === "message" : b.kind === "line" && a.path === b.path && a.side === b.side && a.line === b.line;

/** Whether `place` is a line a comment can go on: inside a hunk of its file in the patch. */
export function postable(files: PatchFile[], place: Place): boolean {
  if (place.kind === "message") return true;
  const file = files.find((f) => f.path === place.path);
  return !!file && showsLine(file, { ...place, id: "", in_diff: true, title: "", draft: "", kind: "other" });
}

/** The line of `file`'s diff on `side` nearest `line`, or null for a file with no line on that side. */
function nearest(file: PatchFile, side: "LEFT" | "RIGHT", line: number): number | null {
  let best: number | null = null;
  for (const hunk of file.diff.hunks) {
    const [start, count] = side === "LEFT" ? [hunk.deletionStart, hunk.deletionCount] : [hunk.additionStart, hunk.additionCount];
    if (count === 0) continue;
    const at = Math.min(Math.max(line, start), start + count - 1);
    if (best === null || Math.abs(at - line) < Math.abs(best - line)) best = at;
  }
  return best;
}

/** Each draft's place, checked against the patch: a cited line inside a hunk stays; one within
 * SNAP_LINES of the diff moves to its nearest line; any other goes in the review's message. Each move
 * says why, in the note the draft shows. */
export function checkDrafts(patch: string, drafts: RawDraft[]): CheckedDraft[] {
  const files = readPatch(patch).files;
  return drafts.map((draft): CheckedDraft => {
    if (!draft.at) return { place: MESSAGE, text: draft.text, note: null };
    const named = `${draft.at.path}:${draft.at.line}`;
    const place: Place = { kind: "line", ...draft.at };
    const file = files.find((f) => f.path === draft.at!.path) ?? files.find((f) => f.path.endsWith(`/${draft.at!.path}`));
    if (!file) return { place: MESSAGE, text: draft.text, note: `${named} isn't in this PR's diff, so this goes in the review message.` };
    const fixed: Place = { ...place, path: file.path };
    if (postable(files, fixed)) return { place: fixed, text: draft.text, note: null };
    const near = nearest(file, draft.at.side, draft.at.line);
    if (near !== null && Math.abs(near - draft.at.line) <= SNAP_LINES)
      return { place: { ...fixed, line: near }, text: draft.text, note: `Moved from line ${draft.at.line} to ${near}, the nearest line in the diff.` };
    return { place: MESSAGE, text: draft.text, note: `Line ${draft.at.line} of ${file.path.split("/").at(-1)} isn't in the diff, so this goes in the review message.` };
  });
}

/** One line of a file's diff, as the Move menu lists it. */
export interface DiffLine {
  side: "LEFT" | "RIGHT";
  line: number;
  sign: "+" | "−" | " ";
  text: string;
}

/** The lines of `file`'s diff in order, added (+), removed (−), and unchanged around them. */
export function diffLines(file: PatchFile): DiffLine[] {
  const out: DiffLine[] = [];
  const { additionLines, deletionLines } = file.diff;
  const clean = (text: string | undefined) => (text ?? "").replace(/\r?\n$/, "");
  for (const hunk of file.diff.hunks) {
    let right = hunk.additionStart;
    let left = hunk.deletionStart;
    for (const part of hunk.hunkContent) {
      if (part.type === "context") {
        for (let i = 0; i < part.lines; i++) out.push({ side: "RIGHT", line: right++, sign: " ", text: clean(additionLines[part.additionLineIndex + i]) }), left++;
      } else {
        for (let i = 0; i < part.deletions; i++) out.push({ side: "LEFT", line: left++, sign: "−", text: clean(deletionLines[part.deletionLineIndex + i]) });
        for (let i = 0; i < part.additions; i++) out.push({ side: "RIGHT", line: right++, sign: "+", text: clean(additionLines[part.additionLineIndex + i]) });
      }
    }
  }
  return out;
}

/** The code on `place`'s line, for the preview beside a draft, or null for the message or a line the
 * patch doesn't have. */
export function lineAt(files: PatchFile[], place: Place): DiffLine | null {
  if (place.kind === "message") return null;
  const file = files.find((f) => f.path === place.path);
  return (file && diffLines(file).find((l) => l.side === place.side && l.line === place.line)) ?? null;
}
