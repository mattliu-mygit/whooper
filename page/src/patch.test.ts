import { describe, expect, it } from "vitest";
import { ORDERS_PATCH } from "./fixtures";
import { readPatch } from "./patch";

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
