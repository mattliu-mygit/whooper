import { parsePatchFiles, type FileDiffMetadata, type LineRange } from "@prompting-time/ui";

// Show more lines around a change, as GitHub does: the code the page shows, a patch's hunks or line
// excerpts of them, widens a window at a time with lines of the head file that `whooper show --file`
// reads from the git objects of the repo's clone. The page keeps which lines of the head file show,
// windows of new-file line numbers, and draws them as a patch of its own: the patch's lines inside the
// windows, and the head file's lines between its hunks as unchanged lines.

/** How many lines one ↑ or ↓ shows. */
export const MORE_LINES = 20;

/** Lines of the head file the page read, by line number, and how many lines it has, once read. */
export interface Loaded {
  lines: ReadonlyMap<number, string>;
  total: number | null;
}

export const NOTHING_LOADED: Loaded = { lines: new Map(), total: null };

/** One row of a file's code: a line of the patch, or a head line between its hunks (text null until read). */
interface Row {
  mark: " " | "+" | "-";
  old: number | null;
  new: number | null;
  text: string | null;
}

/**
 * Hidden lines of the code, above the first window, between two, or below the last: the new-file lines
 * from `from` to `to`, and how many rows show once they open, removed lines among them. Below the last
 * window, `to` and `rows` are null while the file's length is unknown.
 */
export interface Gap {
  at: "top" | "between" | "bottom";
  from: number;
  to: number | null;
  rows: number | null;
}

/** Whether the page can show more lines of file: a changed or renamed file whose new side has lines;
 * an added or deleted file shows whole already. */
export function canShowMore(file: FileDiffMetadata | null): file is FileDiffMetadata {
  return !!file && (file.type === "change" || file.type === "rename-changed") && file.hunks.length > 0 && file.hunks.every((hunk) => hunk.additionCount > 0);
}

const hunkRange = (hunk: FileDiffMetadata["hunks"][number]): LineRange => ({ start: hunk.additionStart, end: hunk.additionStart + hunk.additionCount - 1 });

/** Windows in order, with any that touch or overlap made one. */
export function merged(windows: readonly LineRange[]): LineRange[] {
  const out: LineRange[] = [];
  for (const window of [...windows].sort((a, b) => a.start - b.start)) {
    const last = out.at(-1);
    if (last && window.start <= last.end + 1) last.end = Math.max(last.end, window.end);
    else out.push({ ...window });
  }
  return out;
}

/** The windows a patch file shows whole: its hunks. */
export const hunkWindows = (file: FileDiffMetadata): LineRange[] => merged(file.hunks.map(hunkRange));

/** The windows line excerpts show (excerptFile in @prompting-time/ui): each range with up to 3 lines
 * around it, as far as the patch's hunks go. */
export function excerptWindows(file: FileDiffMetadata, ranges: readonly LineRange[]): LineRange[] {
  const windows: LineRange[] = [];
  for (const range of ranges)
    for (const hunk of file.hunks.map(hunkRange)) {
      const start = Math.max(range.start - 3, hunk.start);
      const end = Math.min(range.end + 3, hunk.end);
      if (start <= end) windows.push({ start, end });
    }
  return merged(windows);
}

const strip = (text: string | undefined) => (text ?? "").replace(/\r?\n$/, "");

/**
 * Every row of file, in order: its hunks' lines, and between them the head lines, each with its old
 * line number, which differs from its new one by what the hunks above added and removed. Rows below
 * the last hunk go to the file's end once its length is known.
 */
function rowsOf(file: FileDiffMetadata, loaded: Loaded): Row[] {
  const rows: Row[] = [];
  const between = (from: number, to: number, shift: number) => {
    for (let line = from; line <= to; line++) rows.push({ mark: " ", old: line + shift, new: line, text: loaded.lines.get(line) ?? null });
  };
  let next = 1;
  for (const hunk of file.hunks) {
    between(next, hunk.additionStart - 1, hunk.deletionStart - hunk.additionStart);
    let [old, line] = [hunk.deletionStart, hunk.additionStart];
    for (const part of hunk.hunkContent) {
      if (part.type === "context") {
        for (let i = 0; i < part.lines; i++) rows.push({ mark: " ", old: old++, new: line++, text: strip(file.additionLines[part.additionLineIndex + i]) });
      } else {
        for (let i = 0; i < part.deletions; i++) rows.push({ mark: "-", old: old++, new: null, text: strip(file.deletionLines[part.deletionLineIndex + i]) });
        for (let i = 0; i < part.additions; i++) rows.push({ mark: "+", old: null, new: line++, text: strip(file.additionLines[part.additionLineIndex + i]) });
      }
    }
    next = hunk.additionStart + hunk.additionCount;
  }
  const last = file.hunks.at(-1);
  if (last && loaded.total !== null) between(next, loaded.total, last.deletionStart + last.deletionCount - next);
  return rows;
}

/** Which rows show in windows: a row with a new line inside one, once its text is read, and a removed
 * line when the new line after it or the one before it shows, as excerptFile has it, so a change shows
 * whole. */
function shownRows(rows: Row[], windows: readonly LineRange[]): boolean[] {
  const inside = (line: number) => windows.some((window) => line >= window.start && line <= window.end);
  const near = (index: number, by: 1 | -1) => {
    for (let i = index + by; i >= 0 && i < rows.length; i += by) if (rows[i].new !== null) return rows[i].new;
    return null;
  };
  return rows.map((row, index) => {
    if (row.text === null) return false;
    if (row.new !== null) return inside(row.new);
    const [after, before] = [near(index, 1), near(index, -1)];
    return (after !== null && inside(after)) || (before !== null && inside(before));
  });
}

/**
 * file with only the rows windows show, the head lines between its hunks among them, as a patch file
 * of its own that Pierre draws with the file's real line numbers; null when no row shows.
 */
export function drawnFile(file: FileDiffMetadata, windows: readonly LineRange[], loaded: Loaded): FileDiffMetadata | null {
  const rows = rowsOf(file, loaded);
  const shown = shownRows(rows, windows);
  const runs: Row[][] = [];
  rows.forEach((row, index) => {
    if (!shown[index]) return;
    if (index > 0 && shown[index - 1]) runs.at(-1)!.push(row);
    else runs.push([row]);
  });
  if (runs.length === 0) return null;
  const header = (run: Row[]) => {
    const side = (key: "old" | "new", skip: Row["mark"]) => {
      const lines = run.filter((row) => row.mark !== skip).map((row) => row[key]!);
      return lines.length > 0 ? `${lines[0]},${lines.length}` : "0,0";
    };
    return `@@ -${side("old", "+")} +${side("new", "-")} @@`;
  };
  const old = file.prevName ?? file.name;
  const text = [
    `diff --git a/${old} b/${file.name}`,
    `--- a/${old}`,
    `+++ b/${file.name}`,
    ...runs.flatMap((run) => [header(run), ...run.map((row) => `${row.mark}${row.text}`)]),
    "",
  ].join("\n");
  return parsePatchFiles(text).flatMap((parsed) => parsed.files)[0] ?? null;
}

/**
 * The hidden lines around windows, top to bottom. Below the last window: the rest of its hunk and of
 * the file, while the file's length is unknown and the patch doesn't show its end (a hunk ends fewer
 * than `context` unchanged lines after its last change only at the file's end), or once read, when
 * lines are left.
 */
export function gapsOf(file: FileDiffMetadata, windows: readonly LineRange[], loaded: Loaded, context: number): Gap[] {
  const rows = rowsOf(file, loaded);
  const shown = shownRows(rows, windows);
  const gaps: Gap[] = [];
  let hidden: Row[] = [];
  let [seen, lastShown] = [false, 0];
  const newLines = () => hidden.flatMap((row) => (row.new === null ? [] : [row.new]));
  rows.forEach((row, index) => {
    if (!shown[index]) {
      hidden.push(row);
      return;
    }
    const lines = newLines();
    if (lines.length > 0) gaps.push({ at: seen ? "between" : "top", from: lines[0], to: lines.at(-1)!, rows: hidden.length });
    hidden = [];
    seen = true;
    if (row.new !== null) lastShown = row.new;
  });
  const last = file.hunks.at(-1)!;
  const total = loaded.total ?? (endsFile(file, context) ? last.additionStart + last.additionCount - 1 : null);
  const lines = newLines();
  if (total === null) gaps.push({ at: "bottom", from: lines[0] ?? lastShown + 1, to: null, rows: null });
  else if (lines.length > 0) gaps.push({ at: "bottom", from: lines[0], to: total, rows: hidden.length });
  return gaps;
}

/** The first and last line from `from` to `to` that the page must read before they show: head lines
 * between the hunks that it has not read; null when it has them all. */
export function unread(file: FileDiffMetadata, loaded: Loaded, from: number, to: number): LineRange | null {
  const ranges = file.hunks.map(hunkRange);
  let first: number | null = null;
  let last: number | null = null;
  for (let line = from; line <= to; line++) {
    if (loaded.lines.has(line) || ranges.some((range) => line >= range.start && line <= range.end)) continue;
    first ??= line;
    last = line;
  }
  return first === null || last === null ? null : { start: first, end: last };
}

/** loaded with lines `lines`, starting at line `start`, and the file's length. */
export function withLines(loaded: Loaded, start: number, lines: readonly string[], total: number): Loaded {
  const next = new Map(loaded.lines);
  lines.forEach((text, index) => next.set(start + index, text));
  return { lines: next, total };
}

/** Whether file's last hunk ends at the file's end: fewer than context unchanged lines after its last change. */
function endsFile(file: FileDiffMetadata, context: number): boolean {
  const last = file.hunks.at(-1);
  if (!last) return true;
  const parts = last.hunkContent;
  const tail = parts.at(-1);
  return !tail || tail.type !== "context" || tail.lines < context;
}
