import { describe, expect, it } from "vitest";
import { assemble, changedPaths, DIFF_BATCH_BYTES, nextBatch, partsArg, type ReadParts } from "./diffParts";
import type { DiffFileEntry } from "./protocol";

const file = (index: number, path: string, bytes: number): DiffFileEntry => ({ index, path, old_path: path, bytes, additions: 1, deletions: 0 });

describe("a big diff's parts", () => {
  it("read the review's first paths first, in batches of about DIFF_BATCH_BYTES, then the rest in order", () => {
    const files = [file(0, "a.go", 1000), file(1, "b.go", DIFF_BATCH_BYTES - 500), file(2, "c.go", 2000), file(3, "d.go", 10)];
    const read: ReadParts = { stamp: "s", parts: new Map() };
    expect(nextBatch(files, read, ["c.go", "a.go"])).toEqual([2, 0]);
    read.parts.set(2, "c").set(0, "a");
    // b.go doesn't fit beside them; with d.go it does.
    expect(nextBatch(files, read, [])).toEqual([1, 3]);
    read.parts.set(1, "b").set(3, "d");
    expect(nextBatch(files, read, [])).toEqual([]);
    expect(assemble(files, read)).toBe("abcd");
  });

  it("assemble what was read in the patch's order, and --diff takes runs as ranges", () => {
    const files = [file(0, "a", 1), file(1, "b", 1), file(2, "c", 1)];
    expect(assemble(files, { stamp: "s", parts: new Map([[2, "C"], [0, "A"]]) })).toBe("AC");
    expect(partsArg([7, 0, 1, 2, 3, 9, 10])).toBe("0-3,7,9-10");
    // One part bigger than a batch still goes, alone.
    expect(nextBatch([file(0, "a", DIFF_BATCH_BYTES * 3), file(1, "b", 1)], { stamp: "s", parts: new Map() }, [])).toEqual([0]);
  });

  it("name the files a review changes, for the highlighter to warm their grammars", () => {
    const patch = "diff --git a/x.go b/x.go\n--- a/x.go\n+++ b/x.go\n@@ -1 +1 @@\n-a\n+b\ndiff --git a/web/y.ts b/web/y.ts\n--- /dev/null\n+++ b/web/y.ts\n";
    expect(changedPaths({ diff: patch, diff_files: null })).toEqual(["x.go", "web/y.ts"]);
    // A deleted file has no path in diff_files.
    expect(changedPaths({ diff: "", diff_files: [file(0, "a.rs", 1), { ...file(1, "b", 1), path: null }] })).toEqual(["a.rs"]);
  });
});
