import {
  createEffect,
  createSignal,
  For,
  onCleanup,
  onSettled,
  Show,
} from "solid-js";
import { StatusLine } from "solid-ditto/chat";
import { Portal } from "@solidjs/web";
import { Button, Textarea } from "solid-ditto";
import { SLOW_MS } from "../feedback";
import { readPatch } from "../patch";
import { askStatus, VETTED, type Ask } from "../protocol";
import { askThreads, type PageStore } from "../store";
import { lineOf } from "./selection";
import {
  checkDrafts,
  diffLines,
  lineAt,
  MESSAGE,
  parseDrafts,
  placeName,
  postable,
  samePlace,
  type Place,
} from "./placeDrafts";

/*
 * PROTOTYPE: turning one Ask answer into one or more drafts, each placed on a line of the diff or in
 * the review's message, behind a dev switcher (?draft=A|B|C on dev/index.html, which passes it to the
 * page's URL). "Draft comments" asks the agent, as a follow-up in the answer's conversation, for the
 * drafts and a place for each (placeDrafts.ts checks the places). Nothing changes the review until the
 * user adds a draft. Each draft moves with its Move menu (any changed line of any file, the review's
 * message, or "Pick a line in the diff", then a click on a line). The variants differ in where the
 * drafts show:
 *   A  a tray of drafts under the answer in the Ask panel, each with the code line it goes on;
 *   B  pending cards in the Diff, under their lines, which also drag to another line; the Ask panel
 *      keeps a short list with Add all;
 *   C  the tray of A, and a one-line pin in the Diff where each draft goes, which drags too.
 * Once the user picks one, the other two and the switcher go.
 */

export type DraftVariant = "A" | "B" | "C";
const VARIANTS: readonly DraftVariant[] = ["A", "B", "C"];
const asked = new URLSearchParams(location.search).get("draft");
export const [draftVariant, setDraftVariant] = createSignal<DraftVariant>(
  VARIANTS.find((v) => v === asked) ?? "A",
);
/** Whether the variant shows drafts in the Diff. */
export const inDiff = () => draftVariant() !== "A";

/** How a draft for the review's message changes it: replaces it, or goes after it. */
export type How = "replace" | "append";

/** The start of each follow-up that drafts comments, which tells those asks from the user's own. */
export const DRAFT_PREFIX = "Draft my review comments from";
export const isDraftAsk = (ask: Ask) => ask.question.startsWith(DRAFT_PREFIX);

/** The follow-up that asks the agent for drafts from `source`'s answer, each headed by its place;
 * `from` is the line the user asked about, when they asked about one. */
export function draftQuestion(source: Ask, from: string | null): string {
  return [
    `${DRAFT_PREFIX} your answer to "${source.question}".`,
    "",
    "Write each comment as me, to the PR's author, as text I can post as it is: no preamble and no list of what you checked.",
    `Put each comment on the line of the diff it is about, usually one your answer cites${from ? `, or ${from}, the line I asked about` : ""}. The line must be inside a hunk of \`diff.patch\`, since GitHub takes comments only there. Put a point that fits no changed line in the review message.`,
    "Write one comment per point, usually one to three. Head each with its place alone, then its text, as in:",
    "",
    "### src/app.ts:42",
    "### src/app.ts:40 (a removed line)",
    "### Review message",
    "",
    "Reply with only the comments.",
  ].join("\n");
}

/** One draft from the answer: its number, text, the place the agent suggested and the place it goes
 * now, why the page moved it from where the agent put it, whether it was added or discarded, the ID
 * of the comment adding it made, and for the review's message, Replace or Append. */
export interface Item {
  n: number;
  text: string;
  suggested: Place;
  place: Place;
  note: string | null;
  status: "pending" | "added" | "discarded";
  added: string | null;
  how: How;
}

/** What the last Add or Discard did, for Undo. */
interface Done {
  said: string;
  items: number[];
  comments: string[];
  message: { before: string; after: string } | null;
}

/** The drafts from one answer, one set at a time: the answer, the follow-up that drafts them, what the
 * user changed in each, the last action and what the page says about it, and the draft waiting for a
 * click on a line. */
interface Session {
  store: PageStore;
  run: string;
  source: Ask;
  from: string | null;
  question: string;
  /** The newest ask's number when it asked, so the follow-up is the first newer ask with its question. */
  after: number;
  /** What the user changed per draft: its text, place, Replace or Append, and whether it was added. */
  edits: Record<number, Partial<Item>>;
  done: Done | null;
  said: string;
  error: string;
  busy: boolean;
  picking: number | null;
}

const [current, setCurrentSignal] = createSignal<Session | null>(null);
// A plain copy, which event handlers read: a signal's write shows only at its next flush.
let plain: Session | null = null;
const setCurrent = (next: Session | null) => {
  plain = next;
  setCurrentSignal(next);
};
const change = (patch: Partial<Session>) =>
  plain && setCurrent({ ...plain, ...patch });
const changeItem = (n: number, patch: Partial<Item>) =>
  plain &&
  change({ edits: { ...plain.edits, [n]: { ...plain.edits[n], ...patch } } });
const changeItems = (ns: number[], patch: Partial<Item>) =>
  plain &&
  change({
    edits: Object.fromEntries([
      ...Object.entries(plain.edits),
      ...ns.map((n) => [n, { ...plain!.edits[n], ...patch }]),
    ]),
  });

/** The open review's drafts, or null. */
export function sessionOf(store: PageStore): Session | null {
  const s = current();
  return s && s.store === store && s.run === store.state.review?.run_id
    ? s
    : null;
}

const allAsks = (store: PageStore) =>
  askThreads(store.state.shown?.asks ?? [], store.state.asked).flat();

/** The follow-up that drafts s, once whooper ask saved it. */
export function draftAsk(store: PageStore, s: Session): Ask | null {
  return (
    allAsks(store).find(
      (a) =>
        a.thread === s.source.thread &&
        a.id > s.after &&
        a.question === s.question,
    ) ?? null
  );
}

/** Where drafting is: drafting, with the follow-up once saved; ready, with the reply, and why
 * drafting failed when the reply is the answer as written; or stopped by the user. */
type Phase =
  | { kind: "drafting"; ask: Ask | null }
  | { kind: "ready"; reply: string; failed: string | null }
  | { kind: "stopped" };

function phase(store: PageStore, s: Session): Phase {
  const raw = (s.source.answer ?? "").trim();
  const ask = draftAsk(store, s);
  if (!ask) {
    const refused = store.askQueue(s.source.thread)?.refused;
    return refused
      ? { kind: "ready", reply: raw, failed: refused }
      : { kind: "drafting", ask: null };
  }
  const status = askStatus(ask);
  if (status === "asking") return { kind: "drafting", ask };
  if (status === "stopped") return { kind: "stopped" };
  if (status === "answered" && ask.answer?.trim())
    return { kind: "ready", reply: ask.answer.trim(), failed: null };
  return {
    kind: "ready",
    reply: raw,
    failed:
      ask.error ||
      (status === "interrupted"
        ? "the agent stopped before it finished."
        : "the agent wrote no drafts."),
  };
}

/** The review's message as saved. */
const savedMessage = (store: PageStore) =>
  store.state.review?.drafts.message ?? "";
const files = (store: PageStore) =>
  readPatch(store.state.review?.patch ?? "").files;

/** Starts drafting comments from `source`'s answer. */
export function startDrafts(
  store: PageStore,
  source: Ask,
  from: string | null,
) {
  const run = store.state.review!.run_id;
  const question = draftQuestion(source, from);
  const after = Math.max(0, ...allAsks(store).map((a) => a.id));
  setCurrent({
    store,
    run,
    source,
    from,
    question,
    after,
    edits: {},
    done: null,
    said: "",
    error: "",
    busy: false,
    picking: null,
  });
  store.followUp(source.thread, question);
}

/** The drafts once the reply is ready, or null before: each from the reply, checked against the patch,
 * with what the user changed; a failed draft is the answer as written, for the review's message. */
export function itemsOf(store: PageStore, s: Session): Item[] | null {
  const ready = phase(store, s);
  if (ready.kind !== "ready") return null;
  const checked = ready.failed
    ? [{ place: MESSAGE, text: ready.reply, note: null }]
    : checkDrafts(store.state.review!.patch, parseDrafts(ready.reply));
  return checked.map((d, i): Item => ({
    n: i + 1,
    text: d.text,
    suggested: d.place,
    place: d.place,
    note: d.note,
    status: "pending",
    added: null,
    how: "append",
    ...s.edits[i + 1],
  }));
}
/** Why drafting failed, once it did. */
const failedOf = (store: PageStore, s: Session) => {
  const now = phase(store, s);
  return now.kind === "ready" ? now.failed : null;
};
const plainItems = () => (plain ? (itemsOf(plain.store, plain) ?? []) : []);

/** The diff the variant asks to show, and the lines in it: Diff views follow it. */
export const [diffRequest, setDiffRequestSignal] = createSignal<{
  store: PageStore;
  path: string | null;
  start: number;
  end: number;
  seq: number;
} | null>(null);
let asks = 0;
let taken = 0;
const setDiffRequest = (request: {
  store: PageStore;
  path: string | null;
  start: number;
  end: number;
}) => setDiffRequestSignal({ ...request, seq: ++asks });
/** The Diff request not yet followed, which the caller now follows, or null. */
export function takeDiffRequest(
  request: ReturnType<typeof diffRequest>,
  store: PageStore,
) {
  if (!request || request.store !== store || request.seq <= taken) return null;
  taken = request.seq;
  return request;
}
const showInDiff = (store: PageStore, place: Place) => {
  if (place.kind === "line")
    setDiffRequest({
      store,
      path: place.path,
      start: place.line,
      end: place.line,
    });
  else setDiffRequest({ store, path: null, start: 0, end: 0 });
};

/** Moves draft n to `place`, says so, and in the Diff follows it. */
export function moveItem(n: number, place: Place) {
  const s = plain;
  const item = plainItems().find((i) => i.n === n);
  if (!s || !item || samePlace(item.place, place))
    return change({ picking: null });
  changeItem(n, { place, note: null });
  change({
    picking: null,
    said: `Draft ${n} moves from ${placeName(item.place)} to ${placeName(place)}. Nothing is added yet.`,
    error: "",
  });
  if (inDiff()) showInDiff(s.store, place);
}

export const editItem = (n: number, text: string) => changeItem(n, { text });
export const setHow = (n: number, how: How) => changeItem(n, { how });

/** Discards the pending drafts `ns`, with Undo. */
export function discardItems(ns: number[]) {
  const pending = plainItems()
    .filter((i) => ns.includes(i.n) && i.status === "pending")
    .map((i) => i.n);
  if (pending.length === 0) return;
  changeItems(pending, { status: "discarded" });
  const said =
    pending.length === 1
      ? `Discarded draft ${pending[0]}.`
      : `Discarded ${pending.length} drafts.`;
  change({
    done: { said, items: pending, comments: [], message: null },
    said,
    error: "",
  });
}

/** Adds the pending drafts `ns`: each on a line as a draft comment marked as from the answer, and
 * those for the message into it, once, under the vetted marker. Keeps what it did for Undo. */
export async function addItems(ns: number[]) {
  const s = plain;
  if (!s || s.busy) return;
  const store = s.store;
  const pending = plainItems().filter(
    (i) => ns.includes(i.n) && i.status === "pending" && i.text.trim(),
  );
  if (pending.length === 0) return;
  change({ busy: true, error: "" });
  const comments: string[] = [];
  const done: number[] = [];
  let message: Done["message"] = null;
  try {
    for (const item of pending) {
      if (item.place.kind !== "line") continue;
      const before = new Set(
        (store.state.review!.drafts.comments ?? []).map((c) => c.id),
      );
      const drafts = await store.changeDraft({
        op: "add",
        path: item.place.path,
        side: item.place.side,
        line: item.place.line,
        text: item.text.trim(),
        fromAsk: s.source.id,
      });
      const id =
        (drafts.comments ?? []).find((c) => !before.has(c.id))?.id ?? null;
      if (id) comments.push(id);
      done.push(item.n);
      changeItem(item.n, { status: "added", added: id });
    }
    const forMessage = pending.filter((i) => i.place.kind === "message");
    if (forMessage.length > 0) {
      const text = `${VETTED}\n\n${forMessage.map((i) => i.text.trim()).join("\n\n")}`;
      const replace = forMessage.some((i) => i.how === "replace");
      let before = "";
      let after = "";
      await store.changeMessage((now) => {
        before = now;
        after = replace || !now.trim() ? text : `${now.trim()}\n\n${text}`;
        return after;
      });
      message = { before, after };
      for (const item of forMessage) {
        done.push(item.n);
        changeItem(item.n, { status: "added" });
      }
    }
    const said = addedWords(plainItems(), done, message);
    change({
      busy: false,
      said,
      done: { said, items: done, comments, message },
    });
  } catch (e) {
    change({
      busy: false,
      error: (e as Error).message,
      done: done.length
        ? {
            said: addedWords(plainItems(), done, message),
            items: done,
            comments,
            message,
          }
        : plain!.done,
    });
  }
}

const addedWords = (items: Item[], ns: number[], message: Done["message"]) => {
  const placed = items.filter((i) => ns.includes(i.n));
  const where = placed.map((i) =>
    i.place.kind === "message"
      ? message && !message.before.trim()
        ? "as the review message"
        : i.how === "replace"
          ? "replacing the review message"
          : "in the review message"
      : `on ${placeName(i.place)}`,
  );
  const head =
    placed.length === 1
      ? `Added draft ${placed[0].n} ${where[0]}.`
      : `Added ${placed.length} drafts: ${[...new Set(where)].join(", ")}.`;
  return `${head} They go out only when you submit the review.`;
};

/** Takes back the last Add or Discard: discards the comments it added and puts the message back while
 * nothing changed it since; the drafts show again. */
export async function undo() {
  const s = plain;
  const done = s?.done;
  if (!s || !done || s.busy) return;
  change({ busy: true, error: "" });
  try {
    for (const id of done.comments) await s.store.discard(id);
    if (done.message) {
      const was = done.message;
      await s.store.changeMessage((now) => {
        if (now !== was.after)
          throw new Error(
            "The message changed since, so Undo left it as it is. The comments are back as drafts.",
          );
        return was.before;
      });
    }
    changeItems(done.items, { status: "pending", added: null });
    change({ busy: false, done: null, said: "Undone. The drafts show again." });
  } catch (e) {
    changeItems(done.items, { status: "pending", added: null });
    change({ busy: false, done: null, error: (e as Error).message });
  }
}

/** Drops the drafts; ones the agent still writes stop. */
export function cancelDrafts(store: PageStore) {
  const s = plain;
  if (!s || s.store !== store) return;
  const now = phase(store, s);
  if (now.kind === "drafting" && now.ask)
    void store.stopAsk(now.ask.id).catch(() => {});
  setCurrent(null);
}

/** Waits for a click on a line of the diff to move draft n there; Esc stops waiting. */
export function startPick(n: number) {
  const s = plain;
  const items = plainItems();
  const item = items.find((i) => i.n === n);
  if (!s || !item) return;
  change({
    picking: n,
    said: `Click a line in the diff for draft ${n}. Esc cancels.`,
    error: "",
  });
  const line =
    item.place.kind === "line"
      ? item.place
      : items.find((i) => i.place.kind === "line")?.place;
  const first = files(s.store)[0];
  if (line) showInDiff(s.store, line);
  else if (first)
    setDiffRequest({ store: s.store, path: first.path, start: 1, end: 1 });
}

/** The line of the diff an event's target sits in, when a comment can go there. */
function placeAt(store: PageStore, event: Event): Place | null {
  const target = event.composedPath()[0];
  if (!(target instanceof Node)) return null;
  const line = lineOf(target);
  return line ? { kind: "line", ...line } : null;
}

/** Where the draft being dragged would land, which the tag beside the pointer says. */
const [dragTag, setDragTag] = createSignal<{
  x: number;
  y: number;
  words: string;
} | null>(null);
let dragging: { store: PageStore; n: number } | null = null;

/** The document-wide listeners for picking a line and dropping a dragged draft: on while the review
 * is open in a variant that uses them. Rendered once, in the review's screen. */
export function PlaceListeners(props: { store: PageStore }) {
  onSettled(() => {
    const click = (event: MouseEvent) => {
      const s = plain;
      if (!s || s.picking === null || s.store !== props.store) return;
      const place = placeAt(props.store, event);
      if (!place) return;
      event.preventDefault();
      event.stopPropagation();
      if (!postable(files(props.store), place)) {
        change({
          said: `${placeName(place)} isn't inside the diff's changes. Pick a line in a hunk.`,
        });
        return;
      }
      moveItem(s.picking, place);
    };
    const keys = (event: KeyboardEvent) => {
      if (
        event.key === "Escape" &&
        plain?.picking !== null &&
        plain?.picking !== undefined
      ) {
        event.preventDefault();
        event.stopPropagation();
        change({ picking: null, said: "Stopped picking a line." });
      }
    };
    const over = (event: DragEvent) => {
      if (!dragging || dragging.store !== props.store) return;
      const toMessage = event
        .composedPath()
        .some(
          (el) =>
            el instanceof HTMLElement && el.dataset.dropMessage !== undefined,
        );
      const place = toMessage ? MESSAGE : placeAt(props.store, event);
      const ok = !!place && postable(files(props.store), place);
      if (ok) event.preventDefault();
      setDragTag({
        x: event.clientX,
        y: event.clientY,
        words: ok
          ? `Move draft ${dragging.n} to ${placeName(place!)}`
          : "Not a line in the diff's changes",
      });
    };
    const drop = (event: DragEvent) => {
      if (!dragging || dragging.store !== props.store) return;
      const toMessage = event
        .composedPath()
        .some(
          (el) =>
            el instanceof HTMLElement && el.dataset.dropMessage !== undefined,
        );
      const place = toMessage ? MESSAGE : placeAt(props.store, event);
      if (place && postable(files(props.store), place)) {
        event.preventDefault();
        moveItem(dragging.n, place);
      }
      dragging = null;
      setDragTag(null);
    };
    document.addEventListener("click", click, true);
    document.addEventListener("keydown", keys, true);
    document.addEventListener("dragover", over, true);
    document.addEventListener("drop", drop, true);
    return () => {
      document.removeEventListener("click", click, true);
      document.removeEventListener("keydown", keys, true);
      document.removeEventListener("dragover", over, true);
      document.removeEventListener("drop", drop, true);
    };
  });
  const picking = () => {
    const s = sessionOf(props.store);
    return s && s.picking !== null ? s.picking : null;
  };
  return (
    <>
      <Show when={picking()}>
        {(n) => (
          <div class="pd-picking" role="status">
            Click a line in the diff for draft {n()}.
            <Button
              onClick={() =>
                change({ picking: null, said: "Stopped picking a line." })
              }
            >
              Cancel <kbd>Esc</kbd>
            </Button>
          </div>
        )}
      </Show>
      <Show when={dragTag()}>
        {(tag) => (
          <div
            class="pd-drag-tag"
            style={{ top: `${tag().y + 14}px`, left: `${tag().x + 14}px` }}
            aria-hidden="true"
          >
            {tag().words}
          </div>
        )}
      </Show>
    </>
  );
}

/** The grip that drags draft n onto another line of the diff, or onto the review message's drafts. */
function Grip(props: { store: PageStore; item: Item }) {
  return (
    <span
      class="pd-grip"
      draggable="true"
      title="Drag to another line"
      onDragStart={(e: DragEvent) => {
        dragging = { store: props.store, n: props.item.n };
        e.dataTransfer?.setData("text/plain", props.item.text);
        if (e.dataTransfer) e.dataTransfer.effectAllowed = "move";
      }}
      onDragEnd={() => {
        dragging = null;
        setDragTag(null);
      }}
    >
      <span aria-hidden="true">⋮⋮</span> Drag
    </span>
  );
}

/** Move ▾: a menu of the places draft n can go, opened by click or Enter, closed by Esc, a click
 * outside, or a choice, which puts the focus back on Move. ↑ and ↓ step through it. It lists every
 * changed line of every file, which suits PRs of a few hundred changed lines; a larger one would want
 * a filter box at the top. */
export function MoveMenu(props: { store: PageStore; item: Item }) {
  const [open, setOpen] = createSignal(false);
  // In a portal fixed to the window beside Move, so a diff's card that clips its overflow doesn't cut
  // it off: under Move, or above it when the window has more room there.
  const [spot, setSpot] = createSignal<Record<string, string>>({});
  let button: HTMLButtonElement | undefined;
  let menu: HTMLDivElement | undefined;
  const close = () => {
    setOpen(false);
    requestAnimationFrame(() => button?.focus());
  };
  const choose = (place: Place) => {
    moveItem(props.item.n, place);
    close();
  };
  const outside = (event: MouseEvent) => {
    if (!open()) return;
    const path = event.composedPath();
    if (!path.includes(menu!) && !path.includes(button!)) setOpen(false);
  };
  // Esc closes the menu wherever the focus is, before anything under it takes the key.
  const escape = (event: KeyboardEvent) => {
    if (event.key !== "Escape" || !open()) return;
    event.preventDefault();
    event.stopPropagation();
    close();
  };
  document.addEventListener("mousedown", outside, true);
  document.addEventListener("keydown", escape, true);
  onCleanup(() => {
    document.removeEventListener("mousedown", outside, true);
    document.removeEventListener("keydown", escape, true);
  });
  const groups = () =>
    files(props.store).map((file) => ({
      path: file.path,
      lines: diffLines(file).filter((l) => l.sign !== " "),
    }));
  const here = (place: Place) => samePlace(place, props.item.place);
  const keys = (event: KeyboardEvent) => {
    const items = [
      ...(menu?.querySelectorAll<HTMLButtonElement>(
        "[role=menuitem]:not([disabled])",
      ) ?? []),
    ];
    const at = items.indexOf(document.activeElement as HTMLButtonElement);
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      const next =
        event.key === "ArrowDown"
          ? (at + 1) % items.length
          : (at - 1 + items.length) % items.length;
      items[next]?.focus();
    }
  };
  return (
    <span class="pd-move">
      <button
        type="button"
        class="pd-move-button"
        aria-haspopup="menu"
        aria-expanded={open() ? "true" : "false"}
        aria-label={`Move draft ${props.item.n}`}
        ref={(el: HTMLButtonElement) => (button = el)}
        onClick={() => {
          const opening = !open();
          if (opening && button) {
            const box = button.getBoundingClientRect();
            const below = window.innerHeight - box.bottom - 12;
            const above = box.top - 12;
            const right = `${Math.max(8, window.innerWidth - box.right)}px`;
            setSpot(
              below >= 240 || below >= above
                ? {
                    top: `${box.bottom + 4}px`,
                    right,
                    "max-block-size": `${Math.min(352, below)}px`,
                  }
                : {
                    bottom: `${window.innerHeight - box.top + 4}px`,
                    right,
                    "max-block-size": `${Math.min(352, above)}px`,
                  },
            );
          }
          setOpen(opening);
          if (opening)
            requestAnimationFrame(() =>
              menu
                ?.querySelector<HTMLButtonElement>(
                  "[role=menuitem]:not([disabled])",
                )
                ?.focus(),
            );
        }}
      >
        Move ▾
      </button>
      <Show when={open()}>
        <Portal>
          <div
            class="pd-menu"
            role="menu"
            aria-label={`Places for draft ${props.item.n}`}
            style={spot()}
            ref={(el: HTMLDivElement) => (menu = el)}
            onKeyDown={keys}
          >
            <Show when={!here(props.item.suggested)}>
              <button
                type="button"
                role="menuitem"
                class="pd-menu-item"
                onClick={() => choose(props.item.suggested)}
              >
                Back to the suggested place: {placeName(props.item.suggested)}
              </button>
            </Show>
            <button
              type="button"
              role="menuitem"
              class="pd-menu-item"
              disabled={here(MESSAGE)}
              onClick={() => choose(MESSAGE)}
            >
              Review message{here(MESSAGE) ? " (here now)" : ""}
            </button>
            <For each={groups()}>
              {(group) => (
                <div role="group" aria-label={group.path} class="pd-menu-group">
                  <p class="pd-menu-file">{group.path}</p>
                  <For each={group.lines}>
                    {(line) => {
                      const place: Place = {
                        kind: "line",
                        path: group.path,
                        side: line.side,
                        line: line.line,
                      };
                      return (
                        <button
                          type="button"
                          role="menuitem"
                          class="pd-menu-item pd-menu-line"
                          disabled={here(place)}
                          onClick={() => choose(place)}
                        >
                          <span class="pd-sign">{line.sign}</span>
                          <span class="pd-menu-num">{line.line}</span>
                          <code>{line.text.trim() || " "}</code>
                          {here(place) ? (
                            <span class="pd-menu-here">here now</span>
                          ) : null}
                        </button>
                      );
                    }}
                  </For>
                </div>
              )}
            </For>
            <button
              type="button"
              role="menuitem"
              class="pd-menu-item"
              onClick={() => {
                setOpen(false);
                startPick(props.item.n);
              }}
            >
              Pick a line in the diff…
            </button>
          </div>
        </Portal>
      </Show>
    </span>
  );
}

/** For a draft that goes in the review's message: Append or Replace, beside the message now. */
function HowChoice(props: { store: PageStore; item: Item }) {
  const lines = () =>
    savedMessage(props.store).trim().split("\n").filter(Boolean);
  return (
    <Show
      when={lines().length > 0}
      fallback={
        <p class="pd-hint">
          The review has no message yet, so this becomes it.
        </p>
      }
    >
      <div
        class="pd-how"
        role="radiogroup"
        aria-label={`How draft ${props.item.n} changes the review message`}
      >
        <label>
          <input
            type="radio"
            name={`pd-how-${props.item.n}`}
            checked={props.item.how === "append"}
            onChange={() => setHow(props.item.n, "append")}
          />{" "}
          Append
        </label>
        <label>
          <input
            type="radio"
            name={`pd-how-${props.item.n}`}
            checked={props.item.how === "replace"}
            onChange={() => setHow(props.item.n, "replace")}
          />{" "}
          Replace
        </label>
        <span class="pd-hint">
          Message now: <q>{lines()[0]}</q>
          {lines().length > 1 ? ` and ${lines().length - 1} more` : ""}
        </span>
      </div>
    </Show>
  );
}

/** The code line a draft goes on, as the diff shows it: its sign, number, and text. */
function CodeLine(props: { store: PageStore; place: Place }) {
  const line = () => lineAt(files(props.store), props.place);
  return (
    <Show when={line()}>
      {(l) => (
        <p class="pd-code" aria-label={`Code on ${placeName(props.place)}`}>
          <span class="pd-sign">{l().sign}</span>
          <span class="pd-menu-num">{l().line}</span>
          <code>{l().text.trim() || " "}</code>
        </p>
      )}
    </Show>
  );
}

/** A pending draft's editor and its Add and Discard. */
function Editor(props: {
  store: PageStore;
  item: Item;
  session: Session;
  rows?: number;
}) {
  return (
    <>
      <Show when={props.item.place.kind === "message"}>
        <HowChoice store={props.store} item={props.item} />
      </Show>
      <Textarea
        class="pd-text"
        label={`Draft ${props.item.n}`}
        rows={props.rows ?? 3}
        grow
        value={props.item.text}
        onInput={(e) => editItem(props.item.n, e.currentTarget.value)}
      />
      <div class="pd-actions">
        <Button
          disabled={
            props.session.busy ||
            !props.item.text.trim() ||
            props.store.locked()
          }
          onClick={() => void addItems([props.item.n])}
        >
          Add
        </Button>
        <Button
          disabled={props.session.busy}
          onClick={() => discardItems([props.item.n])}
        >
          Discard
        </Button>
      </div>
    </>
  );
}

const where = (place: Place) =>
  place.kind === "message" ? "In the review message" : `On ${placeName(place)}`;

/** One draft in the tray: its number and place, Move, why the page moved it, the code line it goes
 * on, and its editor; an added or discarded one folds to a line. */
function TrayItem(props: { store: PageStore; item: Item; session: Session }) {
  return (
    <li class="pd-item" data-status={props.item.status}>
      <Show
        when={props.item.status === "pending"}
        fallback={
          <p class="pd-folded">
            <span class="pd-num">{props.item.n}</span>{" "}
            {props.item.status === "added"
              ? `Added ${where(props.item.place).toLowerCase()}`
              : "Discarded"}
          </p>
        }
      >
        <div class="pd-head">
          <span class="pd-num">{props.item.n}</span>
          <Show
            when={draftVariant() === "C" && props.item.place.kind === "line"}
            fallback={<span class="pd-where">{where(props.item.place)}</span>}
          >
            <button
              type="button"
              class="pd-where pd-link"
              onClick={() => showInDiff(props.store, props.item.place)}
            >
              {where(props.item.place)}
            </button>
          </Show>
          <MoveMenu store={props.store} item={props.item} />
        </div>
        <Show when={props.item.note}>
          {(note) => <p class="pd-note">{note()}</p>}
        </Show>
        <CodeLine store={props.store} place={props.item.place} />
        <Editor store={props.store} item={props.item} session={props.session} />
      </Show>
    </li>
  );
}

/** What the last action did, with Undo, and what the page said last. */
function DoneLine(props: { session: Session }) {
  return (
    <>
      <Show when={props.session.said || props.session.done}>
        <p class="pd-said" role="status">
          <span>{props.session.done?.said ?? props.session.said}</span>
          <Show when={props.session.done}>
            <Button disabled={props.session.busy} onClick={() => void undo()}>
              Undo
            </Button>
          </Show>
        </p>
      </Show>
      <Show when={props.session.error}>
        {(t) => (
          <p class="w-error" role="alert">
            {t()}
          </p>
        )}
      </Show>
    </>
  );
}

/** Add all and Discard all, over two or more pending drafts (one has its own Add and Discard); Done
 * once none is pending. */
function AllActions(props: { store: PageStore; session: Session }) {
  const pending = () =>
    (itemsOf(props.store, props.session) ?? []).filter(
      (i) => i.status === "pending",
    );
  return (
    <Show
      when={pending().length > 1}
      fallback={
        <Show when={pending().length === 0}>
          <div class="pd-actions">
            <Button onClick={() => setCurrent(null)}>Done</Button>
          </div>
        </Show>
      }
    >
      <div class="pd-actions">
        <Button
          variant="primary"
          disabled={props.session.busy || props.store.locked()}
          onClick={() => void addItems(pending().map((i) => i.n))}
        >
          Add all {pending().length}
        </Button>
        <Button
          disabled={props.session.busy}
          onClick={() => discardItems(pending().map((i) => i.n))}
        >
          Discard all
        </Button>
      </div>
    </Show>
  );
}

/** In the variants that show drafts in the Diff, opens it at the first draft's line once the drafts
 * are ready. */
function useShowFirst(store: PageStore) {
  createEffect(
    () => {
      const s = sessionOf(store);
      const first = s && inDiff() ? itemsOf(store, s)?.[0] : undefined;
      return first ? first.place : null;
    },
    (place) => {
      if (place) showInDiff(store, place);
    },
  );
}

/** Drafting's progress, Cancel, and why it failed, which the tray and the list share. */
function Progress(props: { store: PageStore; session: Session }) {
  const now = () => phase(props.store, props.session);
  return (
    <>
      <Show
        when={now().kind === "drafting" && !(now() as { ask: Ask | null }).ask}
      >
        <div class="pd-actions">
          <StatusLine
            label="Drafting comments from the answer…"
            slowAfter={SLOW_MS}
          >
            <Button onClick={() => cancelDrafts(props.store)}>Cancel</Button>
          </StatusLine>
        </div>
      </Show>
      <Show when={failedOf(props.store, props.session)}>
        {(why) => (
          <p class="pd-note" role="alert">
            <strong>Couldn't draft comments:</strong> {why()} The answer as
            written is below, for the review message; edit it before you add it.{" "}
            <button
              type="button"
              class="pd-link"
              onClick={() =>
                startDrafts(
                  props.store,
                  props.session.source,
                  props.session.from,
                )
              }
            >
              Try again
            </button>
          </p>
        )}
      </Show>
    </>
  );
}

/** Variants A and C: the tray of drafts under the answer, in the Ask panel. */
export function DraftTray(props: { store: PageStore; session: Session }) {
  useShowFirst(props.store);
  const items = () => itemsOf(props.store, props.session) ?? [];
  const pending = () => items().filter((i) => i.status === "pending").length;
  return (
    <section class="pd-tray" aria-label="Drafts from this answer">
      <Progress store={props.store} session={props.session} />
      <Show when={items().length > 0}>
        <p class="pd-title">
          {items().length === 1 ? "1 draft" : `${items().length} drafts`} ·{" "}
          {pending() > 0 ? "nothing changes until you add them" : "all handled"}
        </p>
        <ol class="pd-list">
          <For each={items()} keyed={(item) => item.n}>
            {(item) => (
              <TrayItem
                store={props.store}
                item={item()}
                session={props.session}
              />
            )}
          </For>
        </ol>
        <AllActions store={props.store} session={props.session} />
        <DoneLine session={props.session} />
      </Show>
    </section>
  );
}

/** Variant B, in the Ask panel: where each draft sits in the Diff, each a link there, and Add all. */
export function DraftList(props: { store: PageStore; session: Session }) {
  useShowFirst(props.store);
  const items = () => itemsOf(props.store, props.session) ?? [];
  return (
    <section class="pd-tray" aria-label="Drafts from this answer">
      <Progress store={props.store} session={props.session} />
      <Show when={items().length > 0}>
        <p class="pd-title">
          {items().length === 1
            ? "1 draft is in the Diff, not added yet:"
            : `${items().length} drafts are in the Diff, not added yet:`}
        </p>
        <ol class="pd-list pd-list-short">
          <For each={items()} keyed={(item) => item.n}>
            {(item) => (
              <li data-status={item().status}>
                <span class="pd-num">{item().n}</span>{" "}
                <button
                  type="button"
                  class="pd-link"
                  onClick={() => showInDiff(props.store, item().place)}
                >
                  {placeName(item().place)}
                </button>
                {item().status === "pending"
                  ? ""
                  : item().status === "added"
                    ? " · added"
                    : " · discarded"}
              </li>
            )}
          </For>
        </ol>
        <AllActions store={props.store} session={props.session} />
        <DoneLine session={props.session} />
      </Show>
    </section>
  );
}

/** Variant B: a pending draft under its line in the Diff, or in the review message's drafts. */
function PendingCard(props: {
  store: PageStore;
  item: Item;
  session: Session;
}) {
  return (
    <section
      class="pd-pending"
      aria-label={`Draft ${props.item.n} from Ask, not added`}
    >
      <div class="pd-head">
        <Grip store={props.store} item={props.item} />
        <span class="pd-where">
          Draft {props.item.n} from Ask · not added yet
        </span>
        <MoveMenu store={props.store} item={props.item} />
      </div>
      <Show when={props.item.note}>
        {(note) => <p class="pd-note">{note()}</p>}
      </Show>
      <Editor
        store={props.store}
        item={props.item}
        session={props.session}
        rows={3}
      />
    </section>
  );
}

/** Variant C: the one-line pin where a draft goes; its text is edited in the tray. */
function Pin(props: { store: PageStore; item: Item }) {
  return (
    <section class="pd-pin" aria-label={`Draft ${props.item.n} goes here`}>
      <Grip store={props.store} item={props.item} />
      <span class="pd-num">{props.item.n}</span>
      <span class="pd-pin-text">
        Draft {props.item.n} goes here, not added yet:{" "}
        <q>{props.item.text.split("\n")[0]}</q>
      </span>
      <MoveMenu store={props.store} item={props.item} />
    </section>
  );
}

/** The pending drafts on `path` in the Diff, for its annotations. */
export function pendingOn(
  store: PageStore,
  path: string,
): { n: number; side: "LEFT" | "RIGHT"; line: number }[] {
  if (!inDiff()) return [];
  const s = sessionOf(store);
  return ((s && itemsOf(store, s)) ?? []).flatMap((i) =>
    i.status === "pending" && i.place.kind === "line" && i.place.path === path
      ? [{ n: i.n, side: i.place.side, line: i.place.line }]
      : [],
  );
}

/** Variants B and C: what shows under a line of the Diff for draft n. */
export function DiffDraft(props: { store: PageStore; n: number }) {
  const s = () => sessionOf(props.store);
  const item = () => {
    const now = s();
    return (
      (now &&
        itemsOf(props.store, now)?.find(
          (i) => i.n === props.n && i.status === "pending",
        )) ??
      null
    );
  };
  return (
    <Show when={item()}>
      {(i) => (
        <Show
          when={draftVariant() === "B"}
          fallback={<Pin store={props.store} item={i()} />}
        >
          <PendingCard store={props.store} item={i()} session={s()!} />
        </Show>
      )}
    </Show>
  );
}

/** Variants B and C, at the top of the Diff: the drafts for the review message, which also take a
 * dragged draft. While a draft drags and none is there, a drop target says so. */
export function MessageDrafts(props: { store: PageStore }) {
  const s = () => (inDiff() ? sessionOf(props.store) : null);
  const all = () => {
    const now = s();
    return now ? itemsOf(props.store, now) : null;
  };
  const items = () =>
    (all() ?? []).filter(
      (i) => i.status === "pending" && i.place.kind === "message",
    );
  return (
    <Show when={all()}>
      <Show
        when={items().length > 0}
        fallback={
          <Show when={dragTag()}>
            <div class="pd-drop" data-drop-message="">
              Drop here for the review message
            </div>
          </Show>
        }
      >
        <section
          class="pd-message"
          data-drop-message=""
          aria-label="Drafts for the review message"
        >
          <p class="pd-title">
            Review message ·{" "}
            {items().length === 1 ? "1 draft" : `${items().length} drafts`}, not
            added yet
          </p>
          <For each={items()} keyed={(item) => item.n}>
            {(item) => (
              <Show
                when={draftVariant() === "B"}
                fallback={<Pin store={props.store} item={item()} />}
              >
                <PendingCard store={props.store} item={item()} session={s()!} />
              </Show>
            )}
          </For>
        </section>
      </Show>
    </Show>
  );
}

/** The action on an answer that drafts comments from it. */
export function DraftButton(props: {
  store: PageStore;
  ask: Ask;
  from: string | null;
}) {
  return (
    <Button
      disabled={props.store.locked()}
      onClick={() => startDrafts(props.store, props.ask, props.from)}
    >
      Draft comments
    </Button>
  );
}

/** Where the drafts show in the Ask panel: under the follow-up that drafts them once saved, else
 * under its answer. */
export function draftHost(store: PageStore): number | null {
  const s = sessionOf(store);
  if (!s) return null;
  return draftAsk(store, s)?.id ?? s.source.id;
}
