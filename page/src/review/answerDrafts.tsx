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
  MESSAGE,
  parseDrafts,
  placeName,
  postable,
  samePlace,
  type Place,
} from "./placeDrafts";

/*
 * PROTOTYPE: turning one Ask answer into one or more drafts, each placed on a line of the diff or in
 * the review's message. "Draft comments" asks the agent, as a follow-up in the answer's conversation,
 * for the drafts and a place for each (placeDrafts.ts checks the places). Nothing changes the review
 * until the user adds a draft. Each draft shows as a pending card under its line in the Diff, and
 * under the same line in any walkthrough excerpt that shows it, where it drags to another line or
 * moves with its Move menu (any changed line of any file, the review's message, or "Pick a line of
 * code", then a click on a line). Drafts for the review's message show at the top of the Diff. The
 * page stays in the view the user is in: under the answer, a notice lists where each draft went, each
 * a link that opens the Diff there, and then offers Back to walkthrough.
 */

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

/** Lines a draft asks to show: `open` opens the Diff there, from a link the user clicked; without it,
 * the view the user is in follows the draft to its line when it shows that line, as after a move. */
export const [diffRequest, setDiffRequestSignal] = createSignal<{
  store: PageStore;
  path: string | null;
  start: number;
  end: number;
  open: boolean;
  seq: number;
} | null>(null);
let asks = 0;
let taken = 0;
const setDiffRequest = (request: {
  store: PageStore;
  path: string | null;
  start: number;
  end: number;
  open: boolean;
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
const showPlace = (store: PageStore, place: Place, open: boolean) => {
  if (place.kind === "line")
    setDiffRequest({
      store,
      path: place.path,
      start: place.line,
      end: place.line,
      open,
    });
  else setDiffRequest({ store, path: null, start: 0, end: 0, open });
};

/** How to go back to the walkthrough after a draft's link opened the Diff from it, while the Diff
 * shows; OverviewReview sets it. */
export const [diffReturn, setDiffReturn] = createSignal<{
  store: PageStore;
  back(): void;
} | null>(null);

/** Moves draft n to `place`, says so, and the view the user is in follows it when it shows the line. */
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
  showPlace(s.store, place, false);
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

/** Waits for a click on a line of code, in the Diff or a walkthrough excerpt, to move draft n there;
 * Esc stops waiting. */
export function startPick(n: number) {
  const s = plain;
  const items = plainItems();
  const item = items.find((i) => i.n === n);
  if (!s || !item) return;
  change({
    picking: n,
    said: `Click a line of code for draft ${n}. Esc cancels.`,
    error: "",
  });
  const line =
    item.place.kind === "line"
      ? item.place
      : items.find((i) => i.place.kind === "line")?.place;
  const first = files(s.store)[0];
  if (line) showPlace(s.store, line, false);
  else if (first)
    setDiffRequest({
      store: s.store,
      path: first.path,
      start: 1,
      end: 1,
      open: false,
    });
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

/** The document-wide listeners for picking a line and dropping a dragged draft: on while the Diff or
 * the walkthrough shows, each of which renders it once. */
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
            Click a line of code for draft {n()}.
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
              Pick a line of code…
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

/** Drafting's progress, Cancel, and why it failed, under the notice. */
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
            written is draft 1, for the review message, at the top of the Diff; edit
            it before you add it.{" "}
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

/** Under the answer, where the user is: where each draft went, each a link that opens the Diff at it,
 * then Show in diff, or Back to walkthrough once a link opened the Diff from the walkthrough; Add all
 * and Discard all; and what the last action did. */
export function DraftNotice(props: { store: PageStore; session: Session }) {
  const items = () => itemsOf(props.store, props.session) ?? [];
  const first = () =>
    items().find((i) => i.status === "pending") ?? items()[0];
  // Each place once, as two drafts for the review message share it: how many go there, and pending
  // while any is, else added, discarded, or handled for a mix.
  const places = () =>
    items().reduce<{ place: Place; count: number; status: string }[]>(
      (groups, item) => {
        const group = groups.find((g) => samePlace(g.place, item.place));
        if (!group)
          return [...groups, { place: item.place, count: 1, status: item.status }];
        group.count++;
        if (group.status !== item.status)
          group.status =
            group.status === "pending" || item.status === "pending"
              ? "pending"
              : "handled";
        return groups;
      },
      [],
    );
  const back = () => {
    const to = diffReturn();
    return to && to.store === props.store ? to : null;
  };
  return (
    <section class="pd-notice" aria-label="Drafts from this answer">
      <Progress store={props.store} session={props.session} />
      <Show when={items().length > 0}>
        <p class="pd-placed">
          <span class="pd-title">
            {items().length === 1 ? "1 draft placed:" : `${items().length} drafts placed:`}
          </span>{" "}
          <For each={places()} keyed={(group) => placeName(group.place)}>
            {(group, i) => (
              <span data-status={group().status}>
                {i() > 0 ? ", " : ""}
                <button
                  type="button"
                  class="pd-link"
                  onClick={() => showPlace(props.store, group().place, true)}
                >
                  {placeName(group().place)}
                </button>
                {[
                  group().count > 1 ? `${group().count} drafts` : "",
                  group().status === "pending" ? "" : group().status,
                ]
                  .filter(Boolean)
                  .map((words) => ` (${words})`)
                  .join("")}
              </span>
            )}
          </For>
          {" · "}
          <Show
            when={back()}
            fallback={
              <button
                type="button"
                class="pd-link"
                onClick={() => showPlace(props.store, first().place, true)}
              >
                Show in diff
              </button>
            }
          >
            {(to) => (
              <button type="button" class="pd-link" onClick={() => to().back()}>
                Back to walkthrough
              </button>
            )}
          </Show>
        </p>
        <AllActions store={props.store} session={props.session} />
        <DoneLine session={props.session} />
      </Show>
    </section>
  );
}

/** A pending draft under its line, in the Diff or a walkthrough excerpt, or in the review message's
 * drafts. */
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

/** The pending drafts on `path`, for the annotations of a diff or excerpt that shows it. */
export function pendingOn(
  store: PageStore,
  path: string,
): { n: number; side: "LEFT" | "RIGHT"; line: number }[] {
  const s = sessionOf(store);
  return ((s && itemsOf(store, s)) ?? []).flatMap((i) =>
    i.status === "pending" && i.place.kind === "line" && i.place.path === path
      ? [{ n: i.n, side: i.place.side, line: i.place.line }]
      : [],
  );
}

/** What shows under a line of the Diff or a walkthrough excerpt for draft n, while it is pending. */
export function PendingDraft(props: { store: PageStore; n: number }) {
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
      {(i) => <PendingCard store={props.store} item={i()} session={s()!} />}
    </Show>
  );
}

/** At the top of the Diff: the drafts for the review message, which also take a dragged draft. While a
 * draft drags and none is there, a drop target says so. */
export function MessageDrafts(props: { store: PageStore }) {
  const s = () => sessionOf(props.store);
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
              <PendingCard store={props.store} item={item()} session={s()!} />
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
