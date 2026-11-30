import { createMemo } from "solid-js";

const isPlainObject = (value: unknown): value is Record<string, unknown> => {
  if (typeof value !== "object" || value === null) return false;
  const proto = Object.getPrototypeOf(value);
  return proto === Object.prototype || proto === null;
};

/**
 * `next`, with each part equal to the part at the same place in `before` replaced by `before`'s, and
 * `before` itself when all of it is equal. A live re-read of a review parses its patch and copies its
 * data anew; with this, what didn't change keeps its objects, so a diff drawn from them isn't drawn
 * again, which would scroll its code back to the start of its lines. It compares plain data: arrays,
 * plain objects, and primitives; any other object counts as equal only to itself.
 */
export function keepSame<T>(before: T | undefined, next: T): T {
  if (Object.is(before, next)) return next;
  if (Array.isArray(before) && Array.isArray(next)) {
    const kept = next.map((item, index) => keepSame(before[index], item));
    return (kept.length === before.length && kept.every((item, index) => item === before[index]) ? before : kept) as T;
  }
  if (isPlainObject(before) && isPlainObject(next)) {
    const keys = Object.keys(next);
    const kept: Record<string, unknown> = {};
    let same = keys.length === Object.keys(before).length;
    for (const key of keys) {
      kept[key] = keepSame(before[key], next[key]);
      if (!(key in before) || kept[key] !== before[key]) same = false;
    }
    return (same ? before : kept) as T;
  }
  return next;
}

/** A memo whose value keeps the objects of its last value that are still equal, by keepSame, and stays the same when all are. */
export function createSameMemo<T>(compute: () => T) {
  return createMemo<T>((before) => keepSame(before, compute()));
}
