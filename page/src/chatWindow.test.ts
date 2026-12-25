import { describe, expect, it } from "vitest";
import { heldWith, withHeld } from "./chatWindow";
import type { AskChat } from "./protocol";

type Chat = AskChat["chat"];
const user = (seq: number, text = `q${seq}`) => ({ kind: "user" as const, id: `i${seq}`, text, at: seq });
/** A window of a chat of `total` items, from seq `first`, each item a question named by its seq. */
const windowOf = (first: number, count: number, total: number, text?: (seq: number) => string): Chat =>
  ({
    format: 1,
    id: "c1",
    status: "idle",
    queue: [],
    queue_held: false,
    context: null,
    items: Array.from({ length: count }, (_, i) => user(first + i, text?.(first + i))),
    first_seq: first,
    has_older: first > 0,
    has_newer: false,
    total,
  });
const seqs = (chat: Chat) => chat.items.map((item) => (item as { at: number }).at);

describe("a long chat's window", () => {
  it("shows the newest window alone until the reader reads older items", () => {
    const read = windowOf(20, 80, 100);
    expect(withHeld(read, undefined)).toEqual({ chat: read, held: undefined });
  });

  it("keeps the older items in front of each new read, which replaces the items it holds with the same seqs", () => {
    const shown = windowOf(20, 80, 100);
    const held = heldWith(windowOf(0, 20, 100), shown);
    expect(held.first_seq).toBe(0);
    // Two items came, and item 98 changed in place.
    const next = withHeld(windowOf(22, 80, 102, (seq) => (seq === 98 ? "changed" : `q${seq}`)), held);
    expect(seqs(next.chat)).toEqual(Array.from({ length: 102 }, (_, i) => i));
    expect(next.chat.first_seq).toBe(0);
    expect(next.chat.has_older).toBe(false);
    expect((next.chat.items[98] as { text: string }).text).toBe("changed");
    expect(next.held?.items).toHaveLength(102);
  });

  it("drops the held items when more came than one window holds, leaving a gap", () => {
    const held = heldWith(windowOf(0, 20, 100), windowOf(20, 80, 100));
    const read = windowOf(150, 80, 230);
    expect(withHeld(read, held)).toEqual({ chat: read, held: undefined });
  });
});
