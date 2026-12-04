import { highlightCode, type CodeToken, type FileDiffMetadata } from "@prompting-time/ui";

// Regions of code in a diff: the import block, types, constants, functions, classes, and tests a
// file's lines hold, found from the TextMate scopes of the highlighter the diff already uses (Shiki,
// through @prompting-time/ui's highlightCode), so strings, comments, and template literals don't
// fool it. Only the lines the diff draws are read: a patch's hunks, or the lines a block shows.

export type Kind = "imports" | "types" | "constants" | "functions" | "classes" | "tests";

export interface Region {
  kind: Kind;
  /** Words for the region in the outline, such as "Imports", "Types", "storageKey", or "Test TestPassRate". */
  label: string;
  /** The declared names, such as each type of a run of types. */
  names: string[];
  /** Lines of the new file, first and last. */
  start: number;
  end: number;
  /** The line of the new file that declares it, below any comment above it; its first line the diff
   * draws when the declaration sits above the hunk. */
  line: number;
  /** How many lines the change adds in it, and removes from it, removed lines just above its first line included. */
  added: number;
  removed: number;
}

/** One place the code names a function: a line, of the new file or with `old` of the old, and its columns. */
export interface Name {
  line: number;
  old: boolean;
  start: number;
  end: number;
}

/** A function the file defines, with the places the diff's code names it. */
export interface Helper {
  name: string;
  region: Region;
  /** Where its definition names it. */
  definition: Name | null;
  /** Where any other line names it, new lines first, then removed lines; a line inside its own definition isn't one. */
  uses: Name[];
}

export interface Scan {
  regions: Region[];
  helpers: Helper[];
}

/** Shiki's grammar for a file, by its extension: TypeScript, JavaScript, and Go; null for any other. */
export function languageOf(path: string): string | null {
  const extension = /\.(\w+)$/.exec(path)?.[1];
  return ({ ts: "typescript", mts: "typescript", cts: "typescript", tsx: "tsx", js: "javascript", mjs: "javascript", cjs: "javascript", jsx: "jsx", go: "go" } as Record<string, string>)[extension ?? ""] ?? null;
}

/** One line of a hunk as the diff draws it. */
interface Row {
  type: "context" | "addition" | "deletion";
  /** The new file's line, or null for a removed line. */
  line: number | null;
  /** The old file's line, or null for an added line. */
  old: number | null;
  text: string;
}

/** A token of a line: its text, its first column, and its scopes, outermost first. */
interface Piece {
  text: string;
  start: number;
  scopes: string[];
}

type Scoped = Row & { pieces: Piece[] };

/** Each hunk's rows, in order. */
function hunksOf(file: FileDiffMetadata): Row[][] {
  const clean = (text: string | undefined) => (text ?? "").replace(/\r?\n$/, "");
  return file.hunks.map((hunk) => {
    const rows: Row[] = [];
    let old = hunk.deletionStart;
    let line = hunk.additionStart;
    for (const part of hunk.hunkContent) {
      if (part.type === "context") {
        for (let i = 0; i < part.lines; i += 1) rows.push({ type: "context", line: line++, old: old++, text: clean(file.additionLines[part.additionLineIndex + i]) });
      } else {
        for (let i = 0; i < part.deletions; i += 1) rows.push({ type: "deletion", line: null, old: old++, text: clean(file.deletionLines[part.deletionLineIndex + i]) });
        for (let i = 0; i < part.additions; i += 1) rows.push({ type: "addition", line: line++, old: null, text: clean(file.additionLines[part.additionLineIndex + i]) });
      }
    }
    return rows;
  });
}

/** Lines' tokens with their columns, or null when the highlighter has no grammar. */
async function tokenize(lines: readonly string[], language: string): Promise<Piece[][] | null> {
  if (lines.length === 0) return [];
  const tokens = await highlightCode(lines.join("\n"), language, { scopes: true });
  if (!tokens) return null;
  return lines.map((_, index) => {
    let column = 0;
    return (tokens[index] ?? []).map((token: CodeToken) => {
      const piece = { text: token.content, start: column, scopes: token.scopes ?? [] };
      column += token.content.length;
      return piece;
    });
  });
}

const has = (piece: Piece | undefined, scope: string) => !!piece && piece.scopes.some((name) => name === scope || name.startsWith(`${scope}.`));
/** Whether a token is code: not inside a comment or a string, a template literal's included. */
const isCode = (piece: Piece) => !has(piece, "comment") && !has(piece, "string");
const isComment = (piece: Piece) => has(piece, "comment");
/** The line's tokens that aren't blank. */
const solid = (row: Scoped) => row.pieces.filter((piece) => piece.text.trim() !== "");

type Decl = { kind: Kind; name: string; label: string; at: Piece | null };

const TEST_CALLS = new Set(["describe", "it", "test"]);

/** The declaration a line starts, if it starts at its first column, by the scopes of its tokens. */
function declOf(row: Scoped, go: boolean): Decl | null {
  const pieces = solid(row);
  const first = pieces[0];
  if (!first || first.start !== 0 || !isCode(first)) return null;
  const find = (scope: string) => pieces.find((piece) => has(piece, scope)) ?? null;
  if (go) {
    if (has(first, "keyword.package") || has(first, "keyword.control.import")) return { kind: "imports", name: "", label: "Imports", at: null };
    if (has(first, "keyword.const") || has(first, "keyword.var")) {
      const name = find("variable.other.constant") ?? find("variable.other");
      return { kind: "constants", name: name?.text ?? "", label: "Constants", at: name };
    }
    if (has(first, "keyword.type")) {
      const name = find("entity.name.type");
      return { kind: "types", name: name?.text ?? "", label: "Types", at: name };
    }
    if (has(first, "keyword.function")) {
      const name = find("entity.name.function");
      if (!name) return null;
      // A method's receiver comes before its name: func (s *Store) Get().
      const receiver = pieces.slice(1, pieces.indexOf(name)).find((piece) => has(piece, "entity.name.type"));
      if (receiver) return { kind: "functions", name: `${receiver.text}.${name.text}`, label: `${receiver.text}.${name.text}`, at: null };
      if (/^(Test|Benchmark|Fuzz|Example)/.test(name.text)) return { kind: "tests", name: name.text, label: `Test ${name.text}`, at: name };
      return { kind: "functions", name: name.text, label: name.text, at: name };
    }
    return null;
  }
  if (has(first, "keyword.control.import")) return { kind: "imports", name: "", label: "Imports", at: null };
  const fn = pieces.find((piece) => has(piece, "entity.name.function") && (has(piece, "meta.definition.function") || has(piece, "meta.definition.variable")));
  if (fn) return { kind: "functions", name: fn.text, label: fn.text, at: fn };
  const type = find("entity.name.type.class");
  if (type) return { kind: "classes", name: type.text, label: `class ${type.text}`, at: type };
  const alias = pieces.find((piece) => has(piece, "entity.name.type.alias") || has(piece, "entity.name.type.interface") || has(piece, "entity.name.type.enum"));
  if (alias) return { kind: "types", name: alias.text, label: "Types", at: alias };
  if (TEST_CALLS.has(first.text) && has(first, "meta.function-call")) {
    const title = pieces.find((piece) => has(piece, "string") && !has(piece, "punctuation"));
    return { kind: "tests", name: title?.text ?? first.text, label: `Test "${title?.text ?? first.text}"`, at: null };
  }
  if (has(first, "storage.type") || has(first, "keyword.control.export")) {
    const name = pieces.find((piece) => has(piece, "meta.definition.variable") && has(piece, "variable.other"));
    if (name) return { kind: "constants", name: name.text, label: "Constants", at: name };
  }
  return null;
}

/** The change in bracket depth over a line, from its code tokens. */
function depthChange(row: Scoped): number {
  let depth = 0;
  for (const piece of row.pieces) {
    if (!isCode(piece)) continue;
    for (const ch of piece.text) {
      if (ch === "{" || ch === "(" || ch === "[") depth += 1;
      else if (ch === "}" || ch === ")" || ch === "]") depth -= 1;
    }
  }
  return depth;
}

/** Whether a line's code ends mid-statement, as `const x =` or `foo(a,` does, so the next line belongs to it. */
const continues = (row: Scoped) => /(=>|[=,(&|+])$/.test(row.pieces.filter(isCode).map((piece) => piece.text).join("").trimEnd());
/** A comment that starts at the first column, which belongs to the declaration below it. */
const isTopComment = (row: Scoped) => {
  const first = solid(row)[0];
  return !!first && first.start === 0 && isComment(first);
};

/** Kinds whose neighbors merge into one region, such as a run of type aliases. */
const MERGES: Kind[] = ["imports", "types", "constants"];

/**
 * The regions and helpers of the new file's lines the patch file has. A comment right above a
 * declaration belongs to it. Lines at a hunk's top before any declaration belong to the one git names
 * in the hunk's header (`@@ … @@ func writeError(`). Null for a file whose language has no grammar.
 */
export async function scanFile(file: FileDiffMetadata, path: string): Promise<Scan | null> {
  const language = languageOf(path);
  if (!language) return null;
  const go = language === "go";
  const hunks: Scoped[][] = [];
  const contexts: (Decl | null)[] = [];
  for (const [index, rows] of hunksOf(file).entries()) {
    // The new side's lines in order, and the old side's where the hunk removes any, each highlighted as one piece of code.
    const news = rows.filter((row) => row.line !== null);
    const olds = rows.some((row) => row.type === "deletion") ? rows.filter((row) => row.old !== null) : [];
    const header = (file.hunks[index].hunkContext ?? "").trim();
    const [newPieces, oldPieces, headerPieces] = await Promise.all([tokenize(news.map((row) => row.text), language), tokenize(olds.map((row) => row.text), language), tokenize(header ? [header] : [], language)]);
    if (!newPieces || !oldPieces || !headerPieces) return null;
    const pieces = new Map<Row, Piece[]>();
    news.forEach((row, i) => pieces.set(row, newPieces[i]));
    olds.forEach((row, i) => row.type === "deletion" && pieces.set(row, oldPieces[i]));
    hunks.push(rows.map((row) => ({ ...row, pieces: pieces.get(row) ?? [] })));
    contexts.push(header && file.hunks[index].additionStart > 1 ? declOf({ type: "context", line: 0, old: 0, text: header, pieces: headerPieces[0] }, go) : null);
  }
  const regions = regionsOf(hunks, contexts, go);
  return { regions, helpers: helpersOf(hunks, regions, go) };
}

function regionsOf(hunks: Scoped[][], contexts: (Decl | null)[], go: boolean): Region[] {
  const regions: Region[] = [];
  const all = hunks.flat();
  /** The new line each removed line sits above: the next new line in the file's rows. */
  const above = new Map<Scoped, number>();
  for (let i = all.length - 1, next = Infinity; i >= 0; i -= 1) {
    if (all[i].line !== null) next = all[i].line!;
    else above.set(all[i], next);
  }
  const counts = (start: number, end: number) => ({
    added: all.filter((row) => row.type === "addition" && row.line! >= start && row.line! <= end).length,
    removed: all.filter((row) => row.type === "deletion" && above.get(row)! >= start && above.get(row)! <= end).length,
  });
  const push = (decl: Decl, start: number, end: number, line = start) => {
    const last = regions.at(-1);
    if (last && last.kind === decl.kind && MERGES.includes(decl.kind) && start - last.end <= 2) {
      last.end = end;
      if (decl.name) last.names.push(decl.name);
      Object.assign(last, counts(last.start, end));
      return;
    }
    regions.push({ kind: decl.kind, label: decl.label, names: decl.name ? [decl.name] : [], start, end, line, ...counts(start, end) });
  };
  for (const [h, hunk] of hunks.entries()) {
    const lines = hunk.filter((row) => row.line !== null);
    let i = 0;
    const context = contexts[h];
    const first = lines.findIndex((row) => declOf(row, go) || isTopComment(row));
    if (context && first !== 0) {
      const until = first === -1 ? lines.length : first;
      let end = until - 1;
      while (end >= 0 && lines[end].text.trim() === "") end -= 1;
      if (end >= 0) push(context, lines[0].line!, lines[end].line!);
      i = until;
    }
    let comment: number | null = null;
    while (i < lines.length) {
      const row = lines[i];
      if (row.text.trim() === "") {
        comment = null;
        i += 1;
        continue;
      }
      if (isTopComment(row)) {
        comment ??= i;
        i += 1;
        continue;
      }
      const decl = declOf(row, go);
      if (!decl) {
        comment = null;
        i += 1;
        continue;
      }
      let depth = depthChange(row);
      let end = i;
      while (end + 1 < lines.length && (depth > 0 || continues(lines[end]))) {
        end += 1;
        depth += depthChange(lines[end]);
      }
      push(decl, lines[comment ?? i].line!, lines[end].line!, row.line!);
      comment = null;
      i = end + 1;
    }
  }
  // A run of one constant or type reads better by its name.
  for (const region of regions) {
    if (region.names.length === 1 && (region.label === "Constants" || region.label === "Types")) region.label = region.names[0];
  }
  return regions;
}

/**
 * The file's plain functions, each with where the diff's code names it: a token of code, not of a
 * string or comment, whose text is the name. Methods are left out, since their names alone, such as
 * Get, match calls of other types' methods.
 */
function helpersOf(hunks: Scoped[][], regions: Region[], go: boolean): Helper[] {
  const rows = hunks.flat();
  return regions
    .filter((region) => region.kind === "functions" && region.names.length === 1 && !region.names[0].includes("."))
    .map((region) => {
      const name = region.names[0];
      const declLine = rows.find((row) => row.line !== null && row.line >= region.start && row.line <= region.end && declOf(row, go)?.name === name);
      const at = declLine ? declOf(declLine, go)?.at : null;
      const definition = declLine && at ? { line: declLine.line!, old: false, start: at.start, end: at.start + at.text.length } : null;
      const named = (row: Scoped) => row.pieces.filter((piece) => piece.text === name && isCode(piece));
      const uses: Name[] = [];
      for (const row of rows) {
        if (row.line === null || row.line < region.start || row.line > region.end) {
          for (const piece of named(row)) uses.push({ line: row.line ?? row.old!, old: row.line === null, start: piece.start, end: piece.start + piece.text.length });
        }
      }
      uses.sort((a, b) => Number(a.old) - Number(b.old));
      return { name, region, definition, uses };
    });
}

/** The text of each new line the patch file has, by line number. */
export function lineTexts(file: FileDiffMetadata): Map<number, string> {
  return new Map(hunksOf(file).flat().flatMap((row) => (row.line === null ? [] : [[row.line, row.text] as const])));
}

/** Each hunk of a patch file: its first and last line in the new file, and the lines its change
 * touches, in order, each with its text: an added line at its number, and a removed line at the new
 * line below it (or the hunk's last line when none is). A hunk with no new line is left out. */
export function changeSpans(file: FileDiffMetadata): { start: number; end: number; changed: { line: number; text: string }[] }[] {
  return hunksOf(file).flatMap((rows) => {
    const news = rows.filter((row) => row.line !== null).map((row) => row.line!);
    if (news.length === 0) return [];
    const changed = rows.flatMap((row, index) => {
      if (row.type === "addition") return [{ line: row.line!, text: row.text }];
      if (row.type === "deletion") return [{ line: rows.slice(index).find((next) => next.line !== null)?.line ?? news[news.length - 1], text: row.text }];
      return [];
    });
    return changed.length === 0 ? [] : [{ start: news[0], end: news[news.length - 1], changed }];
  });
}
