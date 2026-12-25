import { parsePatchFiles } from "solid-ditto";
import { describe, expect, it } from "vitest";
import { ORDERS_PATCH } from "./fixtures";
import { readPatch, showsLine } from "./patch";

describe("readPatch", () => {
  it("reads every file of a git patch of changed Go files, with its lines, and finds no problem", () => {
    const { files, problem } = readPatch(ORDERS_PATCH);
    expect(problem).toBeNull();
    expect(files.map((f) => [f.path.slice("services/shop/internal/orders/".length), f.status, f.additions, f.deletions, f.diff.hunks.length])).toEqual([
      ["sort.go", "M", 1, 2, 1],
      ["sort_test.go", "M", 3, 0, 1],
      ["field.go", "M", 3, 0, 1],
      ["field_test.go", "M", 5, 0, 1],
    ]);
  });

  it("has no files and no problem for an empty patch", () => {
    expect(readPatch("")).toEqual({ files: [], problem: null });
    expect(readPatch("\n")).toEqual({ files: [], problem: null });
  });

  it("says no file could be read from text that is not a patch", () => {
    expect(readPatch("hello\nnot a patch\n")).toEqual({ files: [], problem: "no file's changes could be read from the patch" });
  });

  it("names a file whose hunks could not be read", () => {
    const broken = ORDERS_PATCH.replace("@@ -20,6 +20,9 @@ const (", "@@ -x,6 +20,9 @@ const (");
    const { files, problem } = readPatch(broken);
    expect(files).toHaveLength(4);
    expect(problem).toBe("the changed lines of services/shop/internal/orders/field.go could not be read");
  });

  it("finds no problem in files git lists with no lines, such as a binary file or a mode change", () => {
    const patch = [
      "diff --git a/logo.png b/logo.png",
      "index 0123456789ab..ba9876543210 100644",
      "Binary files a/logo.png and b/logo.png differ",
      "diff --git a/run.sh b/run.sh",
      "old mode 100644",
      "new mode 100755",
      "",
    ].join("\n");
    const { files, problem } = readPatch(patch);
    expect(files.map((f) => f.path)).toEqual(["logo.png", "run.sh"]);
    expect(problem).toBeNull();
  });
});

describe("readPatch of a patch that grows by parts", () => {
  it("reads the same files as Pierre reads from the whole patch, and keeps those of the parts it read", () => {
    const whole = parsePatchFiles(ORDERS_PATCH).flatMap((parsed) => parsed.files);
    const cut = ORDERS_PATCH.indexOf("\ndiff --git ", ORDERS_PATCH.indexOf("\ndiff --git ") + 1) + 1;
    const first = readPatch(ORDERS_PATCH.slice(0, cut)).files;
    const all = readPatch(ORDERS_PATCH).files;
    expect(all.map((file) => file.diff)).toEqual(whole);
    // The files of the first part are the same objects, so a diff drawn from them isn't drawn again.
    expect(first).toHaveLength(2);
    expect(all.slice(0, 2).map((file) => file.diff)).toEqual(first.map((file) => file.diff));
    expect(all[0].diff).toBe(first[0].diff);
  });

  it("reads a patch with text before its first file, such as a commit message, whole", () => {
    const mail = `From 1234 Mon Sep 17 00:00:00 2001\nSubject: [PATCH] Sort orders\n\n---\n${ORDERS_PATCH}`;
    expect(readPatch(mail).files.map((file) => file.path)).toEqual(readPatch(ORDERS_PATCH).files.map((file) => file.path));
  });
});

describe("showsLine", () => {
  it("counts the lines of each hunk, by side, and not the line after it", () => {
    const patch = ["diff --git a/a.go b/a.go", "--- a/a.go", "+++ b/a.go", "@@ -10,3 +10,4 @@", " x", "-y", "+y2", "+y3", " z", ""].join("\n");
    const [file] = readPatch(patch).files;
    const at = (side: "LEFT" | "RIGHT", line: number) =>
      showsLine(file, { id: "", path: "a.go", side, line, in_diff: true, title: "", draft: "", kind: "comment" });
    // @@ -10,3 +10,4 @@: new lines 10 to 13, old lines 10 to 12.
    expect([9, 10, 13, 14].map((line) => at("RIGHT", line))).toEqual([false, true, true, false]);
    expect([9, 10, 12, 13].map((line) => at("LEFT", line))).toEqual([false, true, true, false]);
  });
});
