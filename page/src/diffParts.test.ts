import { describe, expect, it } from "vitest";
import { assemble, DIFF_BATCH_BYTES, nextBatch, partsArg, type ReadParts } from "./diffParts";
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
});
