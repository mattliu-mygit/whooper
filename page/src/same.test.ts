import { describe, expect, it } from "vitest";
import { ORDERS_PATCH } from "./fixtures";
import { readPatch } from "./patch";
import { keepSame } from "./same";

describe("keepSame", () => {
  it("returns the earlier value when the new one is equal, at every depth", () => {
    const before = { files: [{ path: "a.go", lines: ["x", "y"] }], count: 1 };
    expect(keepSame(before, { files: [{ path: "a.go", lines: ["x", "y"] }], count: 1 })).toBe(before);
  });

  it("keeps each equal part of a changed value, and takes the changed parts", () => {
    const before = { files: [{ path: "a.go" }, { path: "b.go", lines: ["x"] }], count: 2 };
    const kept = keepSame(before, { files: [{ path: "a.go" }, { path: "b.go", lines: ["z"] }], count: 2 });
    expect(kept).not.toBe(before);
    expect(kept).toEqual({ files: [{ path: "a.go" }, { path: "b.go", lines: ["z"] }], count: 2 });
    expect(kept.files[0]).toBe(before.files[0]);
    expect(kept.files[1]).not.toBe(before.files[1]);
  });

  it("takes a value with a key more or fewer, or an array longer or shorter, as changed", () => {
    const before: { a: number; b?: number } = { a: 1 };
    expect(keepSame(before, { a: 1, b: 2 })).toEqual({ a: 1, b: 2 });
    expect(keepSame({ a: 1, b: 2 } as { a: number; b?: number }, { a: 1 })).toEqual({ a: 1 });
    const list = [1, 2];
    expect(keepSame(list, [1, 2, 3])).toEqual([1, 2, 3]);
    expect(keepSame(list, [1])).toEqual([1]);
    expect(keepSame({ a: undefined } as { a?: number; b?: number }, { b: undefined })).toEqual({ b: undefined });
  });

  it("counts a Map, or a class's object, equal only to itself", () => {
    const before = new Map([["a", 1]]);
    const next = new Map([["a", 1]]);
    expect(keepSame(before, next)).toBe(next);
  });

  it("keeps the files of a patch read again, so the diff need not draw them again", () => {
    const before = readPatch(ORDERS_PATCH);
    expect(keepSame(before, readPatch(ORDERS_PATCH))).toBe(before);
    const changed = keepSame(before, readPatch(ORDERS_PATCH.replace("+func", "+func ")));
    expect(changed).not.toBe(before);
    expect(changed.files.filter((file, index) => file === before.files[index]).length).toBe(before.files.length - 1);
  });
});
