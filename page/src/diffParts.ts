import type { DiffFileEntry, Shown } from "./protocol";

/** About how many bytes of a big diff.patch the page reads in one `show-review --diff` call: its first
 * files show within a call's time, and no call nears Prompting Time's 8 MiB limit on output. */
export const DIFF_BATCH_BYTES = 256 * 1024;

/** The parts of one run's big diff.patch the page read, by number, while diff_stamp is the same. */
export type ReadParts = { stamp: string; parts: Map<number, string> };

/** The parts read so far, concatenated in the patch's order: the patch, once all are read. */
export const assemble = (files: readonly DiffFileEntry[], read: ReadParts) =>
  files.flatMap((file) => {
    const text = read.parts.get(file.index);
    return text === undefined ? [] : [text];
  }).join("");

/** The paths the review shows first, in the order it shows them: its layers' files, its places', and
 * those its draft comments sit on, so their parts are read first. */
export function firstPaths(shown: Shown): string[] {
  const overview = shown.overview;
  return [
    ...(overview?.layers.flatMap((layer) => layer.ranges.map((range) => range.path)) ?? []),
    ...(overview?.places.map((place) => place.path) ?? []),
    ...(shown.findings?.findings.map((finding) => finding.path) ?? []),
  ];
}

/** The parts to read next, unread ones of about DIFF_BATCH_BYTES and at least one: first those of the
 * paths in first, in its order, then the rest in the patch's order. */
export function nextBatch(files: readonly DiffFileEntry[], read: ReadParts, first: readonly string[]): number[] {
  const rank = new Map<string, number>();
  first.forEach((path, at) => {
    if (!rank.has(path)) rank.set(path, at);
  });
  const rankOf = (file: DiffFileEntry) =>
    Math.min(rank.get(file.path ?? "") ?? Infinity, rank.get(file.old_path ?? "") ?? Infinity);
  const unread = files.filter((file) => !read.parts.has(file.index)).sort((a, b) => rankOf(a) - rankOf(b) || a.index - b.index);
  const batch: number[] = [];
  let bytes = 0;
  for (const file of unread) {
    if (batch.length > 0 && bytes + file.bytes > DIFF_BATCH_BYTES) break;
    batch.push(file.index);
    bytes += file.bytes;
  }
  return batch;
}

/** Part numbers as --diff takes them: runs of consecutive numbers as ranges, such as 0-3,7. */
export function partsArg(indices: readonly number[]): string {
  const sorted = [...indices].sort((a, b) => a - b);
  const runs: string[] = [];
  for (let i = 0; i < sorted.length; ) {
    let j = i;
    while (j + 1 < sorted.length && sorted[j + 1] === sorted[j] + 1) j += 1;
    runs.push(i === j ? `${sorted[i]}` : `${sorted[i]}-${sorted[j]}`);
    i = j + 1;
  }
  return runs.join(",");
}

/** The paths of the files a review's diff.patch changes: diff_files', or the patch's own headers. */
export function changedPaths(shown: Pick<Shown, "diff" | "diff_files">): string[] {
  if (shown.diff_files) return shown.diff_files.flatMap((file) => (file.path ? [file.path] : []));
  return [...(shown.diff ?? "").matchAll(/^\+\+\+ b\/(.+)$/gm)].map((match) => match[1]);
}
