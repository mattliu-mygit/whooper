import { parsePatchFiles, type FileDiffMetadata } from "@prompting-time/ui";
import { describe, expect, it } from "vitest";
import { HUNKS_PATCH } from "./fixtures";
import { drawnFile, excerptWindows, gapsOf, hunkWindows, NOTHING_LOADED, unread, withLines } from "./lineWindows";

const fileOf = (patch: string): FileDiffMetadata => parsePatchFiles(patch).flatMap((parsed) => parsed.files)[0];
const file = fileOf(HUNKS_PATCH);
/** The head file's lines 1 to 138 as the page would read them: "head n". */
const head = (from: number, to: number) => Array.from({ length: to - from + 1 }, (_, i) => `head ${from + i}`);
const rows = (drawn: FileDiffMetadata | null) =>
  drawn!.hunks.map((hunk) => `-${hunk.deletionStart},${hunk.deletionCount} +${hunk.additionStart},${hunk.additionCount}`);

describe("Show more lines' windows", () => {
  it("starts with the hunks, or a range with 3 lines around it inside the hunks, and names the hidden lines around them", () => {
    // Hunks at new lines 15–21, 42–47, and 89–98.
    expect(hunkWindows(file)).toEqual([{ start: 15, end: 21 }, { start: 42, end: 47 }, { start: 89, end: 98 }]);
    expect(excerptWindows(file, [{ start: 18, end: 18 }])).toEqual([{ start: 15, end: 21 }]);
    expect(excerptWindows(file, [{ start: 44, end: 44 }, { start: 46, end: 46 }])).toEqual([{ start: 42, end: 47 }]);
    expect(gapsOf(file, hunkWindows(file), NOTHING_LOADED, 3)).toEqual([
      { at: "top", from: 1, to: 14, rows: 14 },
      { at: "between", from: 22, to: 41, rows: 20 },
      { at: "between", from: 48, to: 88, rows: 41 },
      // The last hunk ends 3 unchanged lines after its change, so the file may go on.
      { at: "bottom", from: 99, to: null, rows: null },
    ]);
  });

  it("draws the head lines it read between the hunks as unchanged lines, with their old numbers, and joins hunks that meet", () => {
    const loaded = withLines(NOTHING_LOADED, 22, head(22, 41), 138);
    const windows = [{ start: 15, end: 47 }, { start: 89, end: 98 }];
    const drawn = drawnFile(file, windows, loaded);
    // The first hunk added a line, so new line 22 is old line 21.
    expect(rows(drawn)).toEqual(["-15,32 +15,33", "-88,6 +89,10"]);
    expect(drawn!.additionLines.map((line) => line.replace(/\n$/, ""))).toContain("head 22");
    expect(gapsOf(file, windows, loaded, 3).map((gap) => `${gap.at} ${gap.from}-${gap.to} ${gap.rows}`)).toEqual([
      "top 1-14 14",
      "between 48-88 41",
      "bottom 99-138 40",
    ]);
  });

  it("asks only for head lines between hunks that it hasn't read", () => {
    expect(unread(file, NOTHING_LOADED, 10, 20)).toEqual({ start: 10, end: 14 });
    expect(unread(file, NOTHING_LOADED, 15, 21)).toBeNull();
    expect(unread(file, withLines(NOTHING_LOADED, 30, head(30, 41), 138), 25, 45)).toEqual({ start: 25, end: 29 });
  });

  it("knows a file ends where its last hunk ends fewer than 3 unchanged lines after a change, and shows removed lines at the end whole", () => {
    const patch = ["diff --git a/a.go b/a.go", "--- a/a.go", "+++ b/a.go", "@@ -10,4 +10,2 @@", " keep", "+new", "-old", "-gone", "-gone too", ""].join("\n");
    const ending = fileOf(patch);
    expect(gapsOf(ending, hunkWindows(ending), NOTHING_LOADED, 3)).toEqual([{ at: "top", from: 1, to: 9, rows: 9 }]);
    const loaded = withLines(NOTHING_LOADED, 5, head(5, 9), 11);
    const drawn = drawnFile(ending, [{ start: 5, end: 11 }], loaded)!;
    expect(rows(drawn)).toEqual(["-5,9 +5,7"]);
    expect(drawn.deletionLines.slice(-3).map((line) => line.trim())).toEqual(["old", "gone", "gone too"]);
  });
});
