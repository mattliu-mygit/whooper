import { excerptFile, parsePatchFiles, type FileDiffMetadata, type LineRange } from "@prompting-time/ui";
import { readPatch } from "../patch";
import type { Finding, Overview, Review } from "../protocol";
import { draftFindings, droppedComment } from "../store";
import { TITLE } from "../text";
import { aboutOf } from "./Explainer";

/**
 * The text the find bar looks for in what the page holds but doesn't draw, such as a file the Diff
 * doesn't show or a folded layer, written as the page draws it, one line or paragraph per string:
 * a match in it then counts as one the user would see, and stays the same match once it shows.
 */

/** How the walkthrough's undo line words each level the overview gives. */
export const UNDO_WORDS = { easy: "Easy", moderate: "Moderate", hard: "Hard" } as const;

/** query as a pattern that finds it anywhere, in any case; null for an empty query. */
export function findPattern(query: string): RegExp | null {
  return query === "" ? null : new RegExp(query.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"), "giu");
}

/** How many times pattern occurs in texts. */
export function countIn(texts: readonly string[], pattern: RegExp | null): number {
  if (!pattern) return 0;
  return texts.reduce((sum, text) => sum + (text.match(pattern)?.length ?? 0), 0);
}

/** Text with `code` spans, or a comment's Markdown, as the page draws it, without the marks. */
export const plain = (text: string) => text.replace(/\*\*|__|`/g, "").replace(/^\s*(?:[-*>]|#+)\s+/gm, "");

/** The lines of a patch file as Pierre draws them: side by side, each column's lines in turn, or in one column. */
export function drawnLines(file: FileDiffMetadata, layout: "split" | "unified"): string[] {
  const line = (text: string | undefined) => (text ?? "").replace(/\r?\n$/, "");
  if (layout === "split") return [...file.deletionLines, ...file.additionLines].map(line);
  return file.hunks.flatMap((hunk) =>
    hunk.hunkContent.flatMap((part) => {
      const old = file.deletionLines.slice(part.deletionLineIndex, part.deletionLineIndex + (part.type === "context" ? 0 : part.deletions));
      const added = file.additionLines.slice(part.additionLineIndex, part.additionLineIndex + (part.type === "context" ? part.lines : part.additions));
      return [...old, ...added].map(line);
    }),
  );
}

/** The lines a walkthrough draws of a file for ranges: each with up to three lines around it. */
export const excerptLines = (file: FileDiffMetadata | null, ranges: readonly LineRange[]) => {
  const excerpt = file ? excerptFile(file, ranges) : null;
  return excerpt ? drawnLines(excerpt, "unified") : [];
};

/** What a place to look says as PlaceText draws it: what this part is and what the PR changes, what
 * could go wrong, and what to check, or an older review's line on the code and its reason. */
export function placeTexts(place: Overview["places"][number]): string[] {
  const { context, does, risk, check } = place;
  if (does !== undefined && risk !== undefined && check !== undefined)
    return [context ? `${plain(context)} ${plain(does)}` : plain(does), `What could go wrong: ${plain(risk)}`, `What to check: ${plain(check)}`];
  return [...(place.context ? [plain(place.context)] : []), plain(place.reason ?? "")];
}

/** A place's suggested comment as Places to look draws it under the place's code: while the user
 * hasn't dismissed it and no draft comment sits on the place's lines. */
export function suggestionTexts(review: Review, place: Overview["places"][number]): string[] {
  const suggestion = place.suggested_comment;
  if (!suggestion || review.drafts.dismissed?.includes(place.id)) return [];
  const drafted = draftFindings(review).some((f) => f.path === place.path && f.line >= place.start_line && f.line <= place.end_line);
  return drafted ? [] : [plain(suggestion.body)];
}

/** A draft comment's words as its card shows them: what the user chose to send, or what Whooper wrote,
 * and for a candidate the review left out, its line on why. */
export function draftText(review: Review, finding: Finding): string {
  const text = plain(review.drafts.findings[finding.id]?.text ?? finding.draft);
  const dropped = droppedComment(review, finding.id);
  return dropped ? `${text}\nLeft out by ${TITLE}: ${dropped.reason}` : text;
}

/** What the Diff draws of each file: its path, its lines side by side, and its draft comments. */
export function diffTexts(review: Review): string[] {
  const drafts = draftFindings(review);
  return [
    ...readPatch(review.patch).files.flatMap((file) => [file.path, ...drawnLines(file.diff, "split")]),
    ...drafts.map((finding) => draftText(review, finding)),
  ];
}

/** What the walkthrough draws: what the PR does, every place to look with its code, the draft
 * comments, what Whooper checked, and every layer with its code, folded or not. */
export function walkthroughTexts(review: Review): string[] {
  const overview = review.overview;
  if (!overview) return [];
  // A patch that doesn't parse has no text to find; the Diff says why it can't show it.
  const files = (patch: string | null) => {
    try {
      return patch ? parsePatchFiles(patch).flatMap((parsed) => parsed.files) : [];
    } catch {
      return [];
    }
  };
  const patchFiles = files(review.patch);
  const placesFiles = files(review.places_patch);
  const fileAt = (list: FileDiffMetadata[], path: string) => list.find((file) => file.name === path || file.prevName === path) ?? null;
  const about = aboutOf(overview);
  const hasWhat = Boolean(about.what || about.beforeNow || about.rows.length > 0);
  return [
    ...(about.point ? [plain(about.point)] : []),
    ...(about.why ? ["Why", plain(about.why)] : []),
    ...(hasWhat ? ["What it does"] : []),
    ...(about.what ? [plain(about.what)] : []),
    ...(about.beforeNow ? [plain(about.beforeNow)] : []),
    ...about.rows.flatMap((row) => [row.label, plain(row.before), plain(row.after)]),
    ...(about.how ? ["How it works", plain(about.how)] : []),
    ...about.code.map((link) => link.name),
    ...(about.decisions.length > 0 ? ["Design decisions"] : []),
    ...about.decisions.flatMap((d) => [plain(d.choice), `Rather than ${plain(d.alternative)}`, plain(d.tradeoff)]),
    ...(about.fits ? ["Where it fits", plain(about.fits)] : []),
    ...(about.glossary.length > 0 ? ["Terms"] : []),
    ...about.glossary.flatMap((entry) => [entry.term, plain(entry.definition)]),
    ...overview.places.flatMap((place) => [
      place.title,
      ...placeTexts(place),
      plain(place.evidence.detail),
      ...excerptLines(fileAt(placesFiles, place.path) ?? fileAt(patchFiles, place.path), [{ start: place.start_line, end: place.end_line }]),
      ...suggestionTexts(review, place),
    ]),
    ...draftFindings(review).map((finding) => draftText(review, finding)),
    ...overview.checked.map(plain),
    ...overview.not_checked.flatMap((item) => (typeof item === "string" ? [plain(item)] : [plain(item.gap), `To check: ${plain(item.how)}`])),
    ...(overview.undo ? ["Undo", `${UNDO_WORDS[overview.undo.level]} — ${plain(overview.undo.reason)}`] : []),
    ...(overview.can_break ? ["Can break", plain(overview.can_break)] : []),
    ...overview.layers.flatMap((layer) => [
      layer.title,
      plain(layer.intent),
      ...[...new Set(layer.ranges.map((range) => range.path))].flatMap((path) =>
        excerptLines(
          fileAt(patchFiles, path),
          layer.ranges.filter((range) => range.path === path).map((range) => ({ start: range.start_line, end: range.end_line })),
        ),
      ),
    ]),
  ];
}
