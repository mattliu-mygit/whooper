import type { AskChat } from "./protocol";

type Chat = AskChat["chat"];
type ChatItem = Chat["items"][number];

/** The older items of a chat the page read past its newest window, with the window's own items,
 * from the chat's item `first_seq` on. */
export interface Held {
  first_seq: number;
  items: ChatItem[];
}

/**
 * The chat to show for `read`, a new read of a chat's newest window, given the items `held` since
 * the reader asked for older ones, and what to hold next. An item keeps its seq as it changes, so the
 * read's items replace those held with the same seqs, and the held ones before its window stay in
 * front. A read whose window starts past the held items' end, as when more items came than one
 * window holds between two reads, leaves a gap: the held items go, and the chat shows the window, as
 * does one that reaches back past them.
 */
export function withHeld(read: Chat, held: Held | undefined): { chat: Chat; held: Held | undefined } {
  const first = read.first_seq ?? 0;
  // Nothing held, a window that reaches back past what is held, or one that leaves a gap after it.
  if (!held || first <= held.first_seq || first > held.first_seq + held.items.length) return { chat: read, held: undefined };
  const items = [...held.items.slice(0, first - held.first_seq), ...read.items];
  return { chat: { ...read, items, first_seq: held.first_seq, has_older: held.first_seq > 0 }, held: { first_seq: held.first_seq, items } };
}

/** What to hold once `older`, a window of the chat before `shown`'s first item, came in front of it. */
export function heldWith(older: Chat, shown: Chat): Held {
  return { first_seq: older.first_seq ?? 0, items: [...older.items, ...shown.items] };
}
