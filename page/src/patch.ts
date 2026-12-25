import { parsePatchFiles, type FileDiffMetadata } from "solid-ditto";
import type { Finding } from "./protocol";

/** One file of diff.patch, as the file list and the diff show it. */
export interface PatchFile {
  path: string;
  /** A added, D deleted, R renamed, M changed, as in git's status letters. */
  status: "A" | "D" | "R" | "M";
  additions: number;
  deletions: number;
  diff: FileDiffMetadata;
}

const STATUS: Record<FileDiffMetadata["type"], PatchFile["status"]> = {
  new: "A",
  deleted: "D",
  "rename-pure": "R",
  "rename-changed": "R",
  change: "M",
};

/** A review's diff.patch as the diff shows it: its files, and why the diff can't show all of it, or null. */
export interface ReadPatch {
  files: PatchFile[];
  /** Why some or all of the patch can't show, such as a patch Pierre reads no file from; null when every file shows. */
  problem: string | null;
}

/** git diff's line that starts each file's section. */
const FILE_HEADER = /^diff --git /;
/** A hunk's header, which git writes before each hunk's lines. */
const HUNK_HEADER = /^@@ /;

/**
 * The files of a review's diff.patch, in the patch's order, and why the diff can't show them when it
 * can't: Pierre's parser failed, it read no file from a patch that has text, it read fewer files than
 * git's `diff --git` lines name, or a file whose section has hunks came out with none, which would
 * each leave a blank or partial diff. An empty patch has no files and no problem.
 */
export function readPatch(patch: string): ReadPatch {
  let diffs: FileDiffMetadata[];
  try {
    diffs = patchDiffs(patch);
  } catch (error) {
    return { files: [], problem: `the patch could not be parsed (${error instanceof Error ? error.message : String(error)})` };
  }
  const files = diffs.map((diff) => ({
    path: diff.name,
    status: STATUS[diff.type],
    additions: diff.hunks.reduce((sum, hunk) => sum + hunk.additionLines, 0),
    deletions: diff.hunks.reduce((sum, hunk) => sum + hunk.deletionLines, 0),
    diff,
  }));
  return { files, problem: patchProblem(patch, files) };
}

/** Each file section of the patches read lately, `diff --git` to the next, with the files Pierre read
 * from it. A big diff arrives in parts, and each part makes a longer patch that the page reads again,
 * in several places: reading only the sections it hasn't read made the 212 files of a 2.8 MB diff
 * take one read of each, not one of the whole patch per part. Pierre's files are plain data, which
 * nothing changes, so two reads can share them. */
let sections = new Map<string, FileDiffMetadata[]>();
const SECTIONS_KEPT = 4000;

/** The files of patch, each section read once (sections). A patch with text before its first
 * `diff --git` line, such as git format-patch's commit message, is read whole. */
export function patchDiffs(patch: string): FileDiffMetadata[] {
  if (!patch.startsWith("diff --git ")) return parsePatchFiles(patch).flatMap((parsed) => parsed.files);
  const out: FileDiffMetadata[] = [];
  let at = 0;
  while (at < patch.length) {
    const next = patch.indexOf("\ndiff --git ", at);
    const end = next < 0 ? patch.length : next + 1;
    const text = patch.slice(at, end);
    let files = sections.get(text);
    if (!files) {
      files = parsePatchFiles(text).flatMap((parsed) => parsed.files);
      if (sections.size >= SECTIONS_KEPT) sections = new Map();
      sections.set(text, files);
    }
    out.push(...files);
    at = end;
  }
  return out;
}

function patchProblem(patch: string, files: PatchFile[]): string | null {
  if (patch.trim() === "") return null;
  if (files.length === 0) return "no file's changes could be read from the patch";
  const sections = fileSections(patch);
  if (sections.length > files.length) return `only ${files.length} of the ${sections.length} files the patch names could be read`;
  const lost = files.filter((file, index) => file.diff.hunks.length === 0 && sections[index]?.some((line) => HUNK_HEADER.test(line)));
  if (lost.length > 0) return `the changed lines of ${lost.map((file) => file.path).join(", ")} could not be read`;
  return null;
}

/** The patch's lines, split at each `diff --git` line; lines before the first are left out. */
function fileSections(patch: string): string[][] {
  const sections: string[][] = [];
  for (const line of patch.split("\n")) {
    if (FILE_HEADER.test(line)) sections.push([]);
    else sections[sections.length - 1]?.push(line);
  }
  return sections;
}

/**
 * Whether the finding's line shows in the file's diff, so its comment can sit under that line. A
 * patch holds only its hunks, so a line outside them has no row; GitHub takes inline comments only
 * on lines of the diff too. RIGHT lines count in the new file, LEFT lines in the old one.
 */
export function showsLine(file: PatchFile, finding: Finding): boolean {
  return file.diff.hunks.some((hunk) =>
    finding.side === "LEFT"
      ? finding.line >= hunk.deletionStart && finding.line < hunk.deletionStart + hunk.deletionCount
      : finding.line >= hunk.additionStart && finding.line < hunk.additionStart + hunk.additionCount,
  );
}
