import { createEffect, createMemo, createSignal, For, Match, onCleanup, onSettled, Show, Switch, untrack } from "solid-js";
import { Button, ChevronsLeftIcon, ChevronsRightIcon, IconButton, Markdown, createFeedback, FeedbackLine, FEEDBACK_SLOW_MS } from "solid-ditto";
import { AgentChat, Composer, EmptyState, ErrorNotice, Message, Queue, Quote, StatusLine, Step, Steps, StreamingText, Thread } from "solid-ditto/chat";
import { overlayOpen, typing } from "../keys";
import { readPatch, showsLine } from "../patch";
import { askStatus, type Ask, type AskChat, type Review, type SwarmAngle } from "../protocol";
import { createSameMemo } from "../same";
import { askThreads, type AskQueue, type PageStore } from "../store";
import { aiLabel, answerMarkdown, PROGRESS_TICK_MS, progressWords, TITLE } from "../text";
import { ASK_WIDTH, askWidth, fitAskWidth, type AskWidth } from "./askWidth";
import { EDIT_DRAFT } from "../DraftThread";
import { placeCommentBox } from "./commentBox";
import { PrTab } from "./PrTab";
import { canExplainAt, explainAt } from "./CodeExplain";
import { DraftButton, draftHost, DraftList, focusItem, isDraftAsk, itemRequest, itemsOf, sessionOf } from "./answerDrafts";
import { anchorText, readSelection, withQuote, type Anchor, type Rect, type Selected } from "./selection";

/** What the Ask panel shows: a new question, about text the user selected or about the whole review,
 * the conversation ask `id` started, where the next question follows up, or Ask conversation `id` on
 * eevee-chat, which AgentChat draws (AskChatView). */
type Current = { kind: "new"; quote: { text: string; from: string } | null } | { kind: "thread"; id: number } | { kind: "chat"; id: string };

/** The Ask panel's tabs: Ask, the conversation with Whooper's ask agent, and PR, what GitHub says of
 * the pull request (PrTab). */
export type PanelTab = "ask" | "pr";

/** The tab every review's Ask panel opens on: the one chosen last while the page stays loaded. */
export const [panelTab, setPanelTab] = createSignal<PanelTab>("ask");

/**
 * The Ask panel and the selection bar of one open review. Selecting text in the review, in its prose,
 * its findings, or its diff's code, shows a bar at the selection with Ask (A) and Comment (C); Esc
 * closes it. Ask opens the panel on a new question quoting the selection and where it sits; Comment
 * opens a box beside the selection, clear of the draft cards, that saves a draft comment on the
 * selected line of the diff, or for prose adds the quote and the comment to the review's message, and
 * then closes, saying what it did on the Submit and decision bars. The panel folds to a rail on the
 * right, which a click opens on the tab chosen last, and A on its Ask tab; Esc stops the ask that runs
 * in the shown conversation, or else closes it. The handle on its left edge resizes it.
 */
export function createAsk(store: PageStore, quiet: () => boolean = () => false) {
  const [open, setOpen] = createSignal(false);
  const [current, setCurrent] = createSignal<Current>({ kind: "new", quote: null });
  const [queued, setQueued] = createSignal<{ question: string; quote: { text: string; from: string } } | null>(null);
  // Bumped each time the panel should put the focus in its question box.
  const [focusAsk, setFocusAsk] = createSignal(0);
  // A review whose newest ask has no answer, as one still being answered or one interrupted or failed
  // while the user was away, or with an Ask conversation whose turn runs or waits on the user, opens
  // with the panel on that conversation, as the user left it.
  let looked = false;
  createEffect(
    () => {
      const asks = store.state.shown?.asks;
      if (!asks) return null;
      const newest = asks.reduce<Ask | null>((last, ask) => (last && last.id > ask.id ? last : ask), null);
      const chat = [...(store.state.shown?.chats ?? [])].reverse().find((c) => c.chat.status !== "idle");
      return { unanswered: newest && askStatus(newest) !== "answered" ? newest.thread : null, chat: chat?.id ?? null };
    },
    (read) => {
      if (!read || looked) return;
      looked = true;
      // Not over another panel at the right, such as a stack's, which the user opened.
      if ((read.unanswered === null && read.chat === null) || untrack(quiet)) return;
      setCurrent(read.chat !== null ? { kind: "chat", id: read.chat } : { kind: "thread", id: read.unanswered! });
      setOpen(true);
    },
  );
  // A marker at a draft's line asked for the draft: the panel opens on the drafts' conversation, then
  // scrolls to it once the list draws, trying for a few frames.
  createEffect(itemRequest, (asked) => {
    const s = asked && asked.store === store ? untrack(() => sessionOf(store)) : null;
    if (!asked || !s) return;
    setCurrent({ kind: "thread", id: s.source.thread });
    setPanelTab("ask");
    setOpen(true);
    let frames = 10;
    const find = () => {
      if (!focusItem(asked.n) && --frames > 0) requestAnimationFrame(find);
    };
    requestAnimationFrame(find);
  });
  return {
    open,
    current,
    setCurrent,
    focusAsk,
    close: () => setOpen(false),
    /** Opens the panel's Ask tab on a new question about `selected`, or about the whole review. */
    ask(selected: Selected | null) {
      setCurrent({ kind: "new", quote: selected ? { text: selected.text, from: anchorText(selected.anchor) } : null });
      setPanelTab("ask");
      setOpen(true);
      setFocusAsk((n) => n + 1);
    },
    /** Opens the panel's Ask tab on a new question about quote and sends it, as a suggested question
     * of Explain this code does. */
    send(question: string, quote: { text: string; from: string }) {
      setCurrent({ kind: "new", quote });
      setPanelTab("ask");
      setOpen(true);
      setQueued({ question, quote });
    },
    /** The question send queued, which the panel sends once it shows; null once it took it. */
    queued,
    takeQueued: () => setQueued(null),
    /** Opens the panel's Ask tab as it was. */
    show() {
      setPanelTab("ask");
      setOpen(true);
      setFocusAsk((n) => n + 1);
    },
    /** Opens the panel on the tab chosen last, its question box focused on the Ask tab. */
    unfold() {
      setOpen(true);
      if (panelTab() === "ask") setFocusAsk((n) => n + 1);
    },
    store,
  };
}

export type AskState = ReturnType<typeof createAsk>;

/** The anchor a saved ask's `from` names when it is a line of the diff, "path:line" as anchorText
 * words it, and the review's patch shows that line; null for a part of the prose. */
function codeAnchor(review: Review, from: string | null | undefined): Extract<Anchor, { kind: "code" }> | null {
  const match = from ? /^(.+):(\d+)( \(a removed line\))?$/.exec(from) : null;
  if (!match) return null;
  const anchor = { kind: "code" as const, path: match[1], line: Number(match[2]), side: match[3] ? ("LEFT" as const) : ("RIGHT" as const) };
  const file = readPatch(review.patch).files.find((f) => f.path === anchor.path);
  const at = { ...anchor, id: "", in_diff: true, title: "", draft: "", kind: "comment" as const };
  return file && showsLine(file, at) ? anchor : null;
}

/** Saves text as a draft: a comment on the anchor's line of the diff, or else the quote and the text
 * added to the review's message. A comment from ask `fromAsk`'s answer, which an AI wrote, is saved as
 * from that ask, so submit marks it "AI comment (vetted)"; an answer goes in the message only as a
 * draft the user previews (answerDrafts.tsx). Resolves with what it did, in words, and the ID of the
 * comment it added, or null for the message. */
async function saveDraft(
  store: PageStore,
  anchor: Anchor | null,
  quote: string | null,
  text: string,
  from?: { fromAsk: number } | { fromChat: string },
): Promise<{ said: string; id: string | null }> {
  if (anchor?.kind === "code") {
    const before = new Set((store.state.review!.drafts.comments ?? []).map((c) => c.id));
    const drafts = await store.changeDraft({ op: "add", path: anchor.path, side: anchor.side, line: anchor.line, text: text.trim(), ...from });
    const added = (drafts.comments ?? []).find((c) => !before.has(c.id));
    return { said: `Added a draft comment on ${anchorText(anchor)}. It goes out only when you submit the review.`, id: added?.id ?? null };
  }
  const added = quote ? withQuote("", quote, text) : text.trim();
  await store.changeMessage((message) => [message.trim(), added].filter(Boolean).join("\n\n"));
  return { said: "Added to the review's message. It goes out only when you submit the review.", id: null };
}

/** The cards in root, nearest window position `y` first, that `pick` takes. */
function cardsNear(root: HTMLElement, y: number, pick: (card: HTMLElement) => boolean): HTMLElement[] {
  const away = (card: HTMLElement) => Math.abs(card.getBoundingClientRect().top - y);
  return [...root.querySelectorAll<HTMLElement>("section[data-draft-line]")].filter(pick).sort((a, b) => away(a) - away(b));
}

/** The cards drawn for the draft comments on the anchor's line, nearest window position `y` first. */
const cardsOnLine = (root: HTMLElement, anchor: Extract<Anchor, { kind: "code" }>, y: number) =>
  cardsNear(
    root,
    y,
    (card) =>
      card.dataset.draftPath === anchor.path && card.dataset.draftSide === anchor.side && card.dataset.draftLine === String(anchor.line),
  );

/** The boxes of the draft cards the window shows, which the Comment box keeps clear of. */
const shownCards = (root: HTMLElement) =>
  [...root.querySelectorAll("section[data-draft-line]")]
    .map((card) => card.getBoundingClientRect())
    .filter((box) => box.height > 0 && box.bottom > 0 && box.top < window.innerHeight);

/** Scrolls the card of draft comment `id` nearest window position `y` into view and puts the focus on
 * its Edit button, or on the card, once the review draws it, which can take Pierre a few frames; it
 * gives up after a second, as for a line the open view doesn't show. */
function focusCard(root: HTMLElement, id: string, y: number) {
  let tries = 0;
  const look = () => {
    const card = cardsNear(root, y, (c) => c.dataset.draftId === id)[0];
    if (!card) {
      if (++tries < 20) setTimeout(look, 50);
      return;
    }
    card.scrollIntoView?.({ block: "nearest" });
    (card.querySelector<HTMLElement>("[data-draft-edit]") ?? card).focus({ preventScroll: true });
  };
  look();
}

/** A comment the box takes: the selection it opened on, and where the selection's holder was then,
 * to follow the selected line as the review scrolls. */
type Commenting = { at: Selected; holder: Rect };

/** The bar at a selection, and the Comment box it opens, over the review in `root`. */
export function SelectionBar(props: { ask: AskState; root: () => HTMLElement | undefined }) {
  const store = props.ask.store;
  const [selected, setSelected] = createSignal<Selected | null>(null);
  const [commenting, setCommenting] = createSignal<Commenting | null>(null);
  const [spot, setSpot] = createSignal({ top: 0, left: 0 });
  // How many draft comments the selected line had when the box opened.
  const [onLine, setOnLine] = createSignal(0);
  const [words, setWords] = createSignal("");
  const feedback = createFeedback();
  // The plain copies decide in event handlers, since a signal's write shows only at its next flush.
  let shown: Selected | null = null;
  let open: Commenting | null = null;
  let box: HTMLDivElement | undefined;
  let frame = 0;
  const sizes = new ResizeObserver(() => schedule());
  const show = (next: Selected | null) => {
    shown = next;
    setSelected(next);
  };
  const closeBox = () => {
    open = null;
    sizes.disconnect();
    setCommenting(null);
    setWords("");
    feedback.clear();
  };
  /** The selected line's box now: where it was when the box opened, moved as far as its holder moved since. */
  const lineNow = (now: Commenting): Rect => {
    const holder = now.at.holder.getBoundingClientRect();
    const [dy, dx] = now.at.holder.isConnected ? [holder.top - now.holder.top, holder.left - now.holder.left] : [0, 0];
    const rect = now.at.rect;
    return { top: rect.top + dy, bottom: rect.bottom + dy, left: rect.left + dx, right: rect.right + dx };
  };
  /** Puts the box beside the selected line, clear of the draft cards the window shows (placeCommentBox). */
  const reposition = () => {
    const root = props.root();
    if (!open || !root || !box) return;
    const size = { width: box.offsetWidth, height: box.offsetHeight };
    setSpot(placeCommentBox(lineNow(open), shownCards(root), size, { width: window.innerWidth, height: window.innerHeight }));
  };
  // At most once a frame, as the review scrolls, the window resizes, or the box grows a line.
  const schedule = () => {
    if (open && !frame)
      frame = requestAnimationFrame(() => {
        frame = 0;
        reposition();
      });
  };
  const ask = () => {
    const quote = shown;
    show(null);
    props.ask.ask(quote);
  };
  /** The code line the selection sits on, when a row of Explain this code covers it. */
  const explainable = () => {
    const anchor = selected()?.anchor;
    return anchor?.kind === "code" && anchor.side === "RIGHT" && canExplainAt(anchor.path, anchor.line) ? anchor : null;
  };
  /** Opens the explanation of the code around the selected line, and says whether one covers it. */
  const explain = () => {
    const anchor = shown?.anchor;
    if (anchor?.kind !== "code" || anchor.side !== "RIGHT" || !explainAt(anchor.path, anchor.line)) return false;
    show(null);
    window.getSelection()?.removeAllRanges();
    return true;
  };
  const comment = () => {
    const root = props.root();
    if (!shown || !root || store.locked()) return;
    // Read again, for where the selection is now, should the review have scrolled since it settled.
    const at = readSelection(root) ?? shown;
    const holder = at.holder.getBoundingClientRect();
    open = { at, holder: { top: holder.top, bottom: holder.bottom, left: holder.left, right: holder.right } };
    setOnLine(at.anchor.kind === "code" ? cardsOnLine(root, at.anchor, at.rect.bottom).length : 0);
    setSpot(placeCommentBox(at.rect, shownCards(root), { width: 352, height: 220 }, { width: window.innerWidth, height: window.innerHeight }));
    setCommenting(open);
    show(null);
  };
  /** Closes the box and opens the editor of the draft card on the selected line nearest the line. */
  const editInstead = () => {
    const root = props.root();
    const now = open;
    if (!root || !now || now.at.anchor.kind !== "code") return;
    const card = cardsOnLine(root, now.at.anchor, lineNow(now).bottom)[0];
    closeBox();
    if (!card) return;
    card.dispatchEvent(new Event(EDIT_DRAFT));
    card.scrollIntoView?.({ block: "nearest" });
    requestAnimationFrame(() => card.querySelector("textarea")?.focus());
  };
  const dismiss = () => {
    show(null);
    document.getSelection()?.removeAllRanges();
  };
  /** Saves the comment; once it saved, the box closes, the Submit and decision bars say what it did,
   * and the focus goes to the new draft card; a save that failed keeps the box, its text, and "Failed:". */
  async function save() {
    const now = open;
    const text = untrack(words);
    if (!now || !text.trim() || feedback.busy()) return;
    const anchor = now.at.anchor;
    const runId = store.state.review!.run_id;
    let saved = null as { said: string; id: string | null } | null;
    await feedback.run(anchor.kind === "code" ? "Saving the draft comment…" : "Adding to the review's message…", async () => {
      saved = await saveDraft(store, anchor, anchor.kind === "code" ? null : now.at.text, text);
      return {};
    });
    if (!saved) return;
    store.sayDrafts(runId, saved.said);
    // A box Esc closed while it saved, or another selection's box, stays as it is.
    if (open !== now) return;
    const line = lineNow(now);
    closeBox();
    const root = props.root();
    if (saved.id && root) focusCard(root, saved.id, line.bottom);
  }

  onSettled(() => {
    // After the mouse or the keyboard selects, once the selection settles; a drag in progress shows nothing.
    const settle = () =>
      setTimeout(() => {
        const root = props.root();
        if (!root || open) return;
        show(readSelection(root));
      });
    const changed = () => {
      const root = props.root();
      if (shown && root && !readSelection(root)) show(null);
    };
    const keys = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.metaKey || event.ctrlKey || event.altKey) return;
      if (event.key === "Escape" && (shown || open)) {
        event.preventDefault();
        event.stopPropagation();
        if (open) closeBox();
        else dismiss();
        return;
      }
      if (typing(event) || overlayOpen(".ask-comment")) return;
      const key = event.key.toLowerCase();
      if (key === "a" && !open) {
        event.preventDefault();
        if (shown) ask();
        else props.ask.show();
      } else if (key === "c" && shown && !store.locked()) {
        event.preventDefault();
        comment();
      } else if (key === "e" && shown && explain()) {
        event.preventDefault();
      }
    };
    const up = (event: Event) => {
      if (props.root()?.contains(event.target as Node)) settle();
    };
    document.addEventListener("mouseup", up);
    document.addEventListener("keyup", up);
    document.addEventListener("selectionchange", changed);
    // Capture, so Esc closes the bar before the walkthrough's own Esc acts.
    document.addEventListener("keydown", keys, true);
    // Capture, since the review scrolls in its own panes, whose scroll events don't bubble.
    document.addEventListener("scroll", schedule, true);
    window.addEventListener("resize", schedule);
    return () => {
      document.removeEventListener("mouseup", up);
      document.removeEventListener("keyup", up);
      document.removeEventListener("selectionchange", changed);
      document.removeEventListener("keydown", keys, true);
      document.removeEventListener("scroll", schedule, true);
      window.removeEventListener("resize", schedule);
      cancelAnimationFrame(frame);
      sizes.disconnect();
    };
  });

  /** Under the selection, or above it near the window's bottom, inside the window. */
  const place = (rect: Selected["rect"], height: number) => {
    const below = rect.bottom + 6;
    const top = below + height > window.innerHeight ? Math.max(rect.top - height - 6, 8) : below;
    return { top: `${top}px`, left: `${Math.max(8, Math.min(rect.left, window.innerWidth - 360))}px` };
  };
  return (
    <>
      <Show when={selected()}>
        {(at) => (
          <div class="ask-bar" role="toolbar" aria-label="Selected text" style={place(at().rect, 36)} onMouseDown={(event) => event.preventDefault()}>
            <Show when={!store.isLocal()}>
              <button type="button" class="ask-bar-button" onClick={ask}>
                Ask <kbd>A</kbd>
              </button>
            </Show>
            <Show when={!store.locked()}>
              <button type="button" class="ask-bar-button" onClick={comment}>
                Comment <kbd>C</kbd>
              </button>
            </Show>
            <Show when={explainable()}>
              <button type="button" class="ask-bar-button" onClick={() => void explain()}>
                Explain <kbd>E</kbd>
              </button>
            </Show>
          </div>
        )}
      </Show>
      <Show when={commenting()?.at}>
        {(at) => (
          <div
            class="ask-comment"
            role="dialog"
            aria-label={at().anchor.kind === "code" ? `Comment on ${anchorText(at().anchor)}` : "Add to the review's message"}
            style={{ top: `${spot().top}px`, left: `${spot().left}px` }}
            ref={(element: HTMLDivElement) => {
              box = element;
              sizes.observe(element);
              schedule();
            }}
          >
            <p class="ask-comment-head">{at().anchor.kind === "code" ? `Draft comment on ${anchorText(at().anchor)}` : `Add to the review's message, quoting ${at().anchor.kind === "prose" ? (at().anchor as { from: string }).from : ""}`}</p>
            <Show when={onLine() > 0}>
              <p class="w-hint ask-comment-draft">
                {onLine() === 1 ? "This line has a draft comment" : `This line has ${onLine()} draft comments`} ·{" "}
                <button type="button" class="w-link" onClick={editInstead}>
                  {onLine() === 1 ? "Edit it instead" : "Edit the first instead"}
                </button>
              </p>
            </Show>
            <Quote>{at().text}</Quote>
            <textarea
              class="w-textarea"
              aria-label="Comment"
              rows={3}
              value={words()}
              ref={(element: HTMLTextAreaElement) => requestAnimationFrame(() => element.focus())}
              onInput={(event) => setWords(event.currentTarget.value)}
              onKeyDown={(event) => {
                if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) {
                  event.preventDefault();
                  void save();
                }
              }}
            />
            <div class="w-thread-actions">
              <Button variant="primary" disabled={feedback.pending() || !words().trim()} onClick={() => void save()}>
                Save draft <kbd>⌘↵</kbd>
              </Button>
              <Button onClick={closeBox}>Close</Button>
            </div>
            <FeedbackLine line={feedback.line()} held={false} />
          </div>
        )}
      </Show>
    </>
  );
}

/** One question in a conversation, as its saved ask stands: the question, then the agent's reply.
 * The reply is its answer, with Add as draft comment, which saves it on the conversation's line of
 * the diff, or else in the review's message under its quote, either way marked as the answer to this
 * ask; what the agent did so far and the answer so far as the agent writes it, over "Asking…" and
 * Stop, while whooper ask answers it; or "Interrupted" or "Failed:" in red, or "Stopped", under what
 * the answer and the steps got to, with Retry, which asks it again in place. */
function AskItem(props: { store: PageStore; ask: Ask; quote: string | null; from: string | null }) {
  const feedback = createFeedback();
  const retry = createFeedback();
  const stopping = createFeedback();
  // The start of the attempt Retry replaced: a retry that failed before whooper ask started it again
  // says why on its own line, and one that started has its record say how it went.
  let retried: string | undefined;
  const anchor = () => codeAnchor(props.store.state.review!, props.from);
  const status = () => askStatus(props.ask);
  const again = () => {
    retried = props.ask.started_at;
    void retry.run("Asking…", async () => {
      await props.store.retryAsk(props.ask.id);
      return {};
    });
  };
  // The answer so far, while the agent writes it, or as an interrupted or failed answer left it. Each
  // read that finds more draws it again, a few times a second at most, as whooper ask rewrites it
  // at most every 200 ms and Prompting Time says it changed 250 ms after.
  const partial = () => (
    <Show when={props.ask.partial}>
      {(text) => (
        <StreamingText streaming={status() === "asking"}>
          <Markdown content={answerMarkdown(text())} />
        </StreamingText>
      )}
    </Show>
  );
  const retryButton = () => (
    <div class="w-thread-actions">
      <Button onClick={again}>Retry</Button>
    </div>
  );
  const stop = () => {
    void stopping.run("Stopping…", async () => {
      await props.store.stopAsk(props.ask.id);
      return {};
    });
  };
  // An answer whose watchdog saw no activity for [ask] stall_minutes, or that waits for the Mac to be
  // online again, says so, with Retry, which starts the agent again in its session (src/watch.rs).
  const resuming = createFeedback();
  const [clock, setClock] = createSignal(Date.now());
  const ticking = setInterval(() => setClock(Date.now()), PROGRESS_TICK_MS);
  onCleanup(() => clearInterval(ticking));
  const stalled = () => {
    const progress = props.ask.progress;
    return progress && (progress.stalled_since || progress.offline) ? progress : null;
  };
  const resume = () => {
    void resuming.run("Starting the agent again…", async () => {
      await props.store.resumeAsk(props.ask.id);
      return {};
    });
  };
  const steps = () => (
    <Show when={props.ask.steps?.length}>
      <Steps label="What the agent did so far">
        <For each={props.ask.steps}>{(step) => <Step title={step} />}</For>
      </Steps>
    </Show>
  );
  // An answer already on a draft comment says Added, as a place's suggested comment stops being offered
  // once a draft is on its lines; discarding that comment offers it again.
  const added = () => (props.store.state.review!.drafts.comments ?? []).some((comment) => comment.ask === props.ask.id);
  const isDraft = () => isDraftAsk(props.ask);
  // Draft comments asks the agent for drafts from the answer, each placed on a line or in the
  // review's message (answerDrafts.tsx); an answer about a line of the diff also adds as written there.
  const action = () =>
    isDraft() ? undefined : (
      <>
        <Show when={sessionOf(props.store)?.source.id !== props.ask.id}>
          <DraftButton store={props.store} ask={props.ask} from={anchor() ? (props.from ?? null) : null} />
        </Show>
        <Show when={anchor()}>{addDraft()}</Show>
      </>
    );
  const draftHere = () => (draftHost(props.store) === props.ask.id ? sessionOf(props.store) : null);
  const addDraft = () => (
    <Button
      disabled={feedback.pending() || added()}
      onClick={() =>
        void feedback.run("Adding the answer as a draft…", async () => ({
          text: (await saveDraft(props.store, anchor(), props.quote, props.ask.answer ?? "", { fromAsk: props.ask.id })).said,
        }))
      }
    >
      {added() ? "Added" : anchor() ? `Add as draft comment on ${anchor()!.path.split("/").at(-1)}:${anchor()!.line}` : "Add to the review's message"}
    </Button>
  );
  return (
    <div class="ask-answer">
      <Message role="user">
        <Show
          when={props.ask.swarm}
          fallback={<p class="sc-plain">{isDraft() ? "Draft comments from the answer above." : props.ask.question}</p>}
        >
          {(swarm) => (
            <details class="ask-swarm-brief">
              <summary>{agentHeading(swarm())}</summary>
              <p class="sc-plain">{props.ask.question}</p>
            </details>
          )}
        </Show>
      </Message>
      <Message
        role="assistant"
        meta={aiLabel(props.ask.agent) ?? undefined}
        actions={status() === "answered" && !props.store.locked() && !draftHere() ? action() : undefined}
      >
        <Switch>
          {/* Until the retried ask's record says it asks again, which then shows its steps and Stop. */}
          <Match when={retry.pending() && (status() !== "asking" || props.ask.started_at === retried)}>
            <FeedbackLine line={retry.line()} held={false} />
          </Match>
          {/* The drafts under a drafting follow-up hold its text, to edit and place, in its place. */}
          <Match when={status() === "answered" && !(isDraft() && draftHere() && itemsOf(props.store, draftHere()!))}>
            <Markdown content={answerMarkdown(props.ask.answer ?? "")} />
          </Match>
          <Match when={status() === "asking"}>
            {/* The API sends a reply that follows a tool's result only once it ends, so an answer that
                reads files streams in at the end; the steps show what the agent does until then. */}
            {steps()}
            {partial()}
            <Show when={stalled()}>
              {(progress) => (
                <div class="ask-stalled" role="alert">
                  <span>{progressWords(progress(), clock())}</span>
                  <Show when={!progress().offline}>
                    <Button disabled={resuming.pending()} onClick={resume}>
                      Retry
                    </Button>
                  </Show>
                </div>
              )}
            </Show>
            <FeedbackLine line={resuming.line()} held={false} />
            {/* Esc in the panel presses Stop (AskPanel). Asking… says still working once FEEDBACK_SLOW_MS passed
                since the ask started, as for an ask the user left and came back to. */}
            <StatusLine label={isDraft() ? "Drafting comments…" : "Asking…"} since={props.ask.started_at} slowAfter={FEEDBACK_SLOW_MS}>
              <Button data-ask-stop disabled={stopping.pending()} onClick={stop}>
                {stopping.pending() ? "Stopping…" : "Stop"} <kbd>Esc</kbd>
              </Button>
            </StatusLine>
            <Show when={!stopping.pending()}>
              <FeedbackLine line={stopping.line()} held={false} />
            </Show>
          </Match>
          <Match when={status() === "stopped"}>
            {steps()}
            {partial()}
            <p class="w-hint">Stopped before the answer finished.</p>
            {retryButton()}
          </Match>
          <Match when={status() === "interrupted"}>
            {partial()}
            {/* The ask's error, when its process printed something before it died, says how it ended. */}
            <ErrorNotice title="Interrupted: the answer didn't finish." onRetry={again}>
              {props.ask.error}
            </ErrorNotice>
          </Match>
          <Match when={status() === "failed"}>
            {partial()}
            <ErrorNotice title="Failed:" onRetry={again}>
              {props.ask.error || "whooper ask gave no answer."}
            </ErrorNotice>
          </Match>
        </Switch>
        <Show when={!retry.pending() && props.ask.started_at === retried && status() !== "answered"}>
          <FeedbackLine line={retry.line()} held={false} />
        </Show>
      </Message>
      {/* What Add as draft comment did, under its button. */}
      <Show when={status() === "answered"}>
        <FeedbackLine line={feedback.line()} held={false} />
      </Show>
      <Show when={draftHere()}>{(session) => <DraftList store={props.store} session={session()} />}</Show>
    </div>
  );
}

/**
 * The handle on the left edge of a panel at the right, the Ask panel's or a stack's, a separator named
 * `label` that resizes the panel whose id is `controls`: drag it, or focus it and press ← to widen the
 * panel and → to narrow it a step at a time (Shift for four steps), Home for its narrowest and End for
 * its widest; a double-click puts it back at its first width. The panel stays between 320 pixels and
 * 70% of the window, and keeps the width for the next review.
 */
export function ResizeHandle(props: { width: AskWidth; shown: () => number; max: () => number; label: string; controls: string }) {
  // Where the drag started, and the width it last showed, kept here since a signal's write reads back only after its flush.
  let drag: { x: number; from: number; to: number } | null = null;
  const end = (event: PointerEvent) => {
    if (!drag) return;
    const to = drag.to;
    drag = null;
    document.body.classList.remove("ask-resizing");
    (event.currentTarget as HTMLElement).releasePointerCapture?.(event.pointerId);
    props.width.save(to);
  };
  return (
    <div
      class="ask-resize"
      role="separator"
      aria-orientation="vertical"
      aria-label={props.label}
      aria-controls={props.controls}
      aria-valuemin={ASK_WIDTH.min}
      aria-valuemax={props.max()}
      aria-valuenow={props.shown()}
      aria-valuetext={`${props.shown()} pixels wide`}
      tabindex="0"
      onPointerDown={(event) => {
        if (event.button !== 0) return;
        event.preventDefault();
        event.currentTarget.setPointerCapture?.(event.pointerId);
        drag = { x: event.clientX, from: props.shown(), to: props.shown() };
        document.body.classList.add("ask-resizing");
      }}
      onPointerMove={(event) => {
        // The panel sits at the window's right, so moving the handle left widens it.
        if (!drag) return;
        drag.to = fitAskWidth(drag.from + drag.x - event.clientX, window.innerWidth);
        props.width.preview(drag.to);
      }}
      onPointerUp={end}
      onPointerCancel={end}
      onDblClick={() => props.width.save(ASK_WIDTH.initial)}
      onKeyDown={(event) => {
        const step = ASK_WIDTH.step * (event.shiftKey ? 4 : 1);
        const to = { ArrowLeft: props.shown() + step, ArrowRight: props.shown() - step, Home: ASK_WIDTH.min, End: props.max() }[event.key];
        if (to === undefined || event.metaKey || event.ctrlKey || event.altKey) return;
        event.preventDefault();
        props.width.save(fitAskWidth(to, window.innerWidth));
      }}
    />
  );
}

/** What a conversation in the panel's list says beside its first question: how many questions it
 * has, and how its last one stands when it has no answer. */
/** How a conversation is named in the panel's list: a swarm agent's by its angle, a question by its text. */
/** What each agent that runs as a swarm's does, by its angle: the change capture's and the fix agent's
 * (src/swarm.rs CAPTURE, FIXES) aren't the swarm's, which each try to break the PR. */
const OWN_AGENTS: Record<string, { heading: string; thread: string }> = {
  capture: { heading: "Change capture: run the change at the base and the head, and show what differs", thread: "Change capture" },
  fixes: { heading: "Fix agent: fix each included comment that has one clear answer", thread: "Fixes" },
};

/** The titles of the swarm's angles (src/swarm.rs ANGLES), by angle, for a swarm agent's chat, whose
 * settings name only its angle. */
const ANGLE_TITLES: Record<string, string> = {
  inputs: "Edge-case inputs",
  failures: "Failure paths",
  concurrency: "Concurrency and ordering",
  callers: "Callers and stored data",
  trust: "Trust boundaries",
  tests: "The PR's own tests",
};

const agentHeading = (swarm: SwarmAngle) =>
  OWN_AGENTS[swarm.angle]?.heading ?? `Swarm agent · ${swarm.title}: try to break this PR`;

export const threadName = (first: Ask) =>
  first.swarm ? (OWN_AGENTS[first.swarm.angle]?.thread ?? `Swarm · ${first.swarm.title}`) : first.question;

function otherLabel(thread: Ask[]): string {
  const count = thread.length === 1 ? "1 question" : `${thread.length} questions`;
  const last = askStatus(thread[thread.length - 1]);
  const word = { asking: "asking…", interrupted: "interrupted", failed: "failed", stopped: "stopped", answered: "" }[last];
  return word ? `${count} · ${word}` : count;
}

/**
 * An Ask conversation on eevee-chat (src/ask_chat.rs): AgentChat draws the chat whooper show read,
 * with its composer, queue, Stop, and the approvals and questions its agent's mode asks about, whose
 * answers go through Prompting Time's confirmation (answer-approval). Once its turn ended with an
 * answer, the answer adds as a draft comment on the line the conversation's quote sits on, or to the
 * review's message, as an ask's does, unless `drafts` is false, as on a failed review's screen,
 * which has no drafts. Why Whooper refused an action shows under it.
 */
export function AskChatView(props: { store: PageStore; chat: AskChat; drafts?: boolean }) {
  const feedback = createFeedback();
  const [refused, setRefused] = createSignal<string | null>(null);
  const go = (work: () => Promise<void>) => {
    setRefused(null);
    work().catch((e: unknown) => setRefused(e instanceof Error ? e.message : String(e)));
  };
  const on = () => props.store.chat(props.chat.id);
  const actions = {
    send: (text: string) => go(() => on().send(text)),
    steer: (message: { text: string } | { queued: string }) => go(() => on().steer(message)),
    stop: () => go(() => on().stop()),
    answer: (request: string, reply: { option: string; guidance?: string } | { answers: string[] }) => go(() => on().answer(request, reply)),
    queueEdit: (id: string, text: string) => go(() => on().queueEdit(id, text)),
    queueRemove: (id: string) => go(() => on().queueRemove(id)),
    queueResume: () => go(() => on().queueResume()),
  };
  const anchor = () => codeAnchor(props.store.state.review!, props.chat.from);
  // The agent's last message, once its turn ended as completed, with nothing after it but that end.
  const answer = () => {
    const items = props.chat.chat.items;
    const ended = items.at(-1);
    const said = items.at(-2);
    if (props.chat.chat.status !== "idle" || ended?.kind !== "ended" || ended.reason !== "completed" || said?.kind !== "assistant") return null;
    return said.text;
  };
  const added = () => (props.store.state.review!.drafts.comments ?? []).some((c) => c.chat === props.chat.id && c.text === answer()?.trim());
  return (
    <>
      <AgentChat
        class="ask-chat"
        state={props.chat.chat}
        actions={actions}
        label="Ask a follow-up"
        renderText={(text) => <Markdown content={answerMarkdown(text())} />}
      />
      <Show when={props.drafts !== false && answer() && !props.store.locked() ? answer() : null}>
        {(text) => (
          <div class="ask-chat-draft">
            <Button
              disabled={feedback.pending() || added()}
              onClick={() =>
                void feedback.run("Adding the answer as a draft…", async () => ({
                  text: (await saveDraft(props.store, anchor(), props.chat.quote, text(), { fromChat: props.chat.id })).said,
                }))
              }
            >
              {added() ? "Added" : anchor() ? `Add the answer as a draft comment on ${anchor()!.path.split("/").at(-1)}:${anchor()!.line}` : "Add the answer to the review's message"}
            </Button>
          </div>
        )}
      </Show>
      <FeedbackLine line={feedback.line()} held={false} />
      <Show when={refused()}>{(why) => <ErrorNotice title="Whooper refused that">{why()}</ErrorNotice>}</Show>
    </>
  );
}

/** A chat's name in Other conversations: a job's by what it does, as a swarm agent's by its angle's
 * title, and a question's by its first message, cut to a line. */
export function chatName(chat: AskChat): string {
  if (chat.kind === "capture") return OWN_AGENTS.capture.thread;
  if (chat.kind === "fixes") return OWN_AGENTS.fixes.thread;
  if (chat.kind === "swarm") return `Swarm · ${ANGLE_TITLES[chat.angle ?? ""] ?? chat.angle ?? "agent"}`;
  const first = chat.chat.items.find((i) => i.kind === "user");
  return first && "text" in first ? first.text.split("\n")[0] : "A conversation";
}

/** What Other conversations says of a chat: how many messages, and what its turn does. */
function chatLabel(chat: AskChat): string {
  const count = chat.chat.items.filter((i) => i.kind === "user").length;
  const word = { idle: "", waiting: "waiting…", running: "asking…", needs_you: "needs you", stopping: "stopping…" }[chat.chat.status];
  const messages = count === 1 ? "1 question" : `${count} questions`;
  return word ? `${messages} · ${word}` : messages;
}

/** What a new question the panel sends is about: text the user selected, or the whole review. */
type About = { quote: string; from: string } | null;

/** The Ask panel at the review's right: a conversation with Whooper's ask agent about this PR, which
 * folds to a rail, and which its left edge resizes. */
export function AskPanel(props: { ask: AskState; width?: AskWidth }) {
  const store = props.ask.store;
  const width = props.width ?? askWidth;
  const [windowWidth, setWindowWidth] = createSignal(window.innerWidth);
  onSettled(() => {
    const resized = () => setWindowWidth(window.innerWidth);
    window.addEventListener("resize", resized);
    return () => window.removeEventListener("resize", resized);
  });
  const shownWidth = () => fitAskWidth(width.width(), windowWidth());
  const maxWidth = () => fitAskWidth(Number.POSITIVE_INFINITY, windowWidth());
  // A new read of the review brings new objects for the same asks; the ones that are equal stay as
  // they were, so an answer isn't drawn again, which would scroll the panel and lose a selection in it.
  const threads = createSameMemo(() => askThreads(store.state.shown?.asks ?? [], store.state.asked));
  const chats = createSameMemo(() => store.state.shown?.chats ?? []);
  const shownChat = () => {
    const now = props.ask.current();
    return now.kind === "chat" ? chats().find((c) => c.id === now.id) ?? null : null;
  };
  const [question, setQuestion] = createSignal("");
  // The question that runs, shown in the conversation while it does, or after it failed.
  const [asked, setAsked] = createSignal<string | null>(null);
  const feedback = createFeedback();
  // Swarm: starts the agents, then shows the first one's conversation, the others under Other
  // conversations; a refusal says why on the panel's line.
  const swarming = createFeedback();
  function startSwarm() {
    void swarming.run("Starting the swarm…", async () => {
      const started = await store.startSwarm();
      const first = started.asks[0];
      if (first) props.ask.setCurrent({ kind: "chat", id: first.chat });
      return { text: `Started ${started.asks.length} agents trying to break this PR.` };
    });
  }
  // The new question sent and not yet answered, with the asks the review had then, until whooper
  // ask's record of it, which it writes as it starts, arrives with a read of the review: from then the
  // record shows the question and how it goes, as it does after the user leaves and comes back. A
  // follow-up goes through the conversation's queue in the store instead (store.followUp).
  const [sending, setSending] = createSignal<{ text: string; about: About; before: ReadonlySet<number> } | null>(null);
  const arrived = createMemo(() => {
    const now = sending();
    if (!now) return null;
    return (
      threads()
        .flat()
        .find((a) => !now.before.has(a.id) && a.question === now.text && a.thread === a.id && (a.quote ?? null) === (now.about?.quote ?? null)) ?? null
    );
  });
  let box: HTMLTextAreaElement | undefined;
  const thread = () => {
    const now = props.ask.current();
    return now.kind === "thread" ? threads().find((t) => t[0].id === now.id) ?? null : null;
  };
  const quote = () => {
    const now = props.ask.current();
    if (now.kind === "new") return now.quote;
    const chat = shownChat();
    if (chat) return chat.quote ? { text: chat.quote, from: chat.from ?? "the review" } : null;
    const first = thread()?.[0];
    return first?.quote ? { text: first.quote, from: first.from ?? "the review" } : null;
  };
  const others = () => threads().filter((t) => t !== thread());
  const otherChats = () => chats().filter((c) => c.id !== shownChat()?.id);
  // The shown conversation's queue, whether an answer runs in it, and why its queue waits, if it does:
  // whooper ask's refusal, or "" after its last ask failed or was interrupted.
  const queue = () => {
    const t = thread();
    return t ? store.askQueue(t[0].id) : undefined;
  };
  const running = () => {
    const t = thread();
    return !!t && (!!queue()?.sending || askStatus(t[t.length - 1]) === "asking");
  };
  const paused = () => {
    const t = thread();
    const q = queue();
    if (!t || !q?.queued.length || running()) return null;
    if (q.refused !== null) return q.refused;
    const last = askStatus(t[t.length - 1]);
    if (last === "stopped") return "you stopped the answer";
    return ["failed", "interrupted"].includes(last) ? "" : null;
  };
  // A follow-up sent and not yet recorded: whooper ask writes its record as it starts.
  const followingUp = () => {
    const now = queue()?.sending;
    return now && !thread()?.some((a) => a.id > now.after) ? now.question : null;
  };
  // Whether the box's question goes in the conversation's queue rather than at once.
  const queues = () => running() || (queue()?.queued.length ?? 0) > 0;
  // The queued follow-up whose editor is open, which holds its conversation's queue meanwhile.
  const [editing, setEditing] = createSignal<Editing | null>(null);
  createEffect(editing, (now) => (now ? store.holdQueue(now.thread) : undefined));

  /** Sends the question in the box, or `asked` in its place, as a question queued from elsewhere: a
   * follow-up goes in the conversation's queue, which asks it at once when nothing runs or waits. */
  async function send(asked?: string) {
    const text = (asked ?? untrack(question)).trim();
    if (!text) return;
    const now = untrack(props.ask.current);
    if (now.kind === "thread") {
      store.followUp(now.id, text);
      setQuestion("");
      return;
    }
    if (now.kind === "chat") {
      setQuestion("");
      void store.chat(now.id).send(text).catch(() => setQuestion(text));
      return;
    }
    if (feedback.busy()) return;
    const about: About = now.quote ? { quote: now.quote.text, from: now.quote.from } : null;
    setSending({ text, about, before: new Set(untrack(threads).flat().map((a) => a.id)) });
    setAsked(text);
    setQuestion("");
    let failed = true;
    await feedback.run("Asking…", async () => {
      const saved = await store.askInPanel(text, about);
      failed = false;
      props.ask.setCurrent("chat" in saved ? { kind: "chat", id: saved.chat } : { kind: "thread", id: saved.thread });
      return {};
    });
    const recorded = untrack(arrived) !== null;
    setSending(null);
    // A question whose record arrived says how it failed there, with Retry; one refused before
    // whooper ask started it goes back in the box, to send again.
    if (failed && recorded) feedback.clear();
    if (failed && !recorded) setQuestion(text);
    else setAsked(null);
  }

  // A question send queued goes out once the panel shows, as if typed in its box.
  createEffect(
    () => props.ask.queued(),
    (now) => {
      if (!now) return;
      props.ask.takeQueued();
      // While another question of the panel runs, it waits in the box.
      if (untrack(feedback.busy)) setQuestion(now.question);
      else void send(now.question);
    },
  );
  // A new question's record, once it arrives, shows in its own conversation.
  createEffect(
    () => arrived()?.thread ?? null,
    (thread) => {
      if (thread !== null && untrack(props.ask.current).kind === "new") props.ask.setCurrent({ kind: "thread", id: thread });
    },
  );
  // Another conversation, or a new question, starts without the last one's pending or failed line,
  // but the conversation of the question that runs keeps its line.
  createEffect(
    () => props.ask.current(),
    (now) => {
      // The panel shows the same conversation again once its first question's call ends.
      if (untrack(editing)?.thread !== (now.kind === "thread" ? now.id : null)) setEditing(null);
      const running = untrack(() => arrived()?.thread);
      if (now.kind === "thread" && now.id === running) return;
      feedback.clear();
      setAsked(null);
    },
  );
  // The question box takes the focus each time something opens the panel for a question.
  createEffect(
    () => props.ask.focusAsk(),
    () => {
      requestAnimationFrame(() => box?.focus());
    },
  );

  // The conversations not shown, the chats first, as the newer ones.
  const otherConversations = () => (
    <Show when={others().length + otherChats().length > 0}>
      <details class="ask-others">
        <summary>Other conversations · {others().length + otherChats().length}</summary>
        <ul>
          <For each={otherChats()}>
            {(c) => (
              <li>
                <button type="button" class="ask-other" onClick={() => props.ask.setCurrent({ kind: "chat", id: c.id })}>
                  <span class="ask-other-text">{chatName(c)}</span>
                  <span class="walk-count">{chatLabel(c)}</span>
                </button>
              </li>
            )}
          </For>
          <For each={others()}>
            {(t) => (
              <li>
                <button type="button" class="ask-other" onClick={() => props.ask.setCurrent({ kind: "thread", id: t[0].id })}>
                  <span class="ask-other-text">{threadName(t[0])}</span>
                  <span class="walk-count">{otherLabel(t)}</span>
                </button>
              </li>
            )}
          </For>
        </ul>
      </details>
    </Show>
  );

  return (
    <Show
      when={props.ask.open()}
      fallback={
        <button type="button" class="ask-rail" aria-expanded="false" title="Open the Ask panel (A opens its Ask tab)" onClick={() => props.ask.unfold()}>
          <ChevronsLeftIcon />
          <span class="ask-rail-label">Ask · PR · A</span>
        </button>
      }
    >
      <aside
        id="ask-panel"
        class="ask-panel"
        aria-label={panelTab() === "ask" ? "Ask about this PR" : "PR details"}
        style={{ "--ask-width": `${shownWidth()}px` }}
        onKeyDown={(event) => {
          if (event.key !== "Escape" || event.defaultPrevented) return;
          event.preventDefault();
          // Esc stops the shown conversation's ask that runs, and closes the panel when none runs. The
          // selection bar, the Comment box, and the find bar take their Esc before it gets here.
          const stop = event.currentTarget.querySelector<HTMLButtonElement>("[data-ask-stop]");
          if (stop) stop.click();
          else props.ask.close();
        }}
      >
        <ResizeHandle width={width} shown={shownWidth} max={maxWidth} label="Resize the Ask panel" controls="ask-panel" />
        <header class="ask-panel-head">
          <PanelTabs />
          <span class="w-spacer" />
          <Show when={panelTab() === "ask" && (props.ask.current().kind !== "new" || quote())}>
            <Button onClick={() => props.ask.ask(null)}>New question</Button>
          </Show>
          <Show when={panelTab() === "ask" && !store.isLocal()}>
            <Button
              disabled={swarming.pending() || store.locked()}
              title="Start agents that each try to break this PR from one angle, each in a checkout of its own; Settings sets how many"
              onClick={startSwarm}
            >
              Swarm
            </Button>
          </Show>
          <IconButton label="Fold the Ask panel" onClick={() => props.ask.close()}>
            <ChevronsRightIcon />
          </IconButton>
        </header>
        <Show
          when={panelTab() === "ask"}
          fallback={
            <div class="ask-tab" role="tabpanel" id="ask-panel-pr" aria-labelledby="ask-tab-pr">
              <PrTab store={store} />
            </div>
          }
        >
        <div class="ask-tab" role="tabpanel" id="ask-panel-ask" aria-labelledby="ask-tab-ask">
        {/* By id, so a new read of the chat passes AgentChat its new state rather than drawing it again. */}
        <Show
          when={shownChat()?.id}
          fallback={
        <>
        {/* It keeps the newest text in view while the reader is at the end, as an answer streams in. */}
        <Thread label="Conversation" class="ask-thread">
          {otherConversations()}
          <Show when={quote()}>
            {(q) => (
              <Quote source={`Selected in ${q().from}`}>{q().text}</Quote>
            )}
          </Show>
          {/* By number, since a new read of the review brings new objects for the same asks, and each answer keeps its line. */}
          <For each={(thread() ?? []).map((item) => item.id)}>
            {(id) => (
              <Show when={thread()?.find((item) => item.id === id)}>
                {(item) => <AskItem store={store} ask={item()} quote={thread()?.[0].quote ?? null} from={thread()?.[0].from ?? null} />}
              </Show>
            )}
          </For>
          <Show when={followingUp()}>
            {(text) => (
              <div class="ask-answer">
                <Message role="user">
                  <p class="sc-plain">{text()}</p>
                </Message>
                <StatusLine label="Asking…" />
              </div>
            )}
          </Show>
          <Show when={thread() && queue()?.queued.length ? thread()![0].id : null}>
            {(id) => (
              <AskQueueList
                store={store}
                thread={id()}
                queue={queue()!}
                paused={paused()}
                editing={editing()}
                edit={setEditing}
                done={() => {
                  setEditing(null);
                  box?.focus();
                }}
              />
            )}
          </Show>
          <Show when={!arrived()}>
            <Show when={feedback.line() ? asked() : null}>
              {(text) => (
                <Message role="user">
                  <p class="sc-plain">{text()}</p>
                </Message>
              )}
            </Show>
            <FeedbackLine line={feedback.line()} held={false} />
          </Show>
          <FeedbackLine line={swarming.line()} held={false} />
          <Show when={!thread() && !quote() && !asked()}>
            <EmptyState>
              <Show when={!store.isLocal()} fallback="Your agent reviewed this local work. Its swarm and capture agents' conversations show here; ask from the agent with whooper review-local-work.">
              {/* A narrow pane's panel covers the review, where no text can be selected, so the hint hides there (review.css). */}
              Ask anything about this pull request<span class="ask-select-hint">, or select text in the review and press A</span>. {TITLE}'s agent answers from the review's record. Swarm starts agents that each try to break the PR from one angle, as many as Settings sets. Nothing posts.
              </Show>
            </EmptyState>
          </Show>
        </Thread>
        {/* ⌘↵ sends, as everywhere on the page; plain Enter types a newline, so the footer names the key,
            as the page's other buttons show theirs, since the box's send button is an icon. While an
            answer runs, it queues. A review of local work only shows its conversations: the agent that
            ran review-local-work asks. */}
        <Show when={!store.isLocal()}>
        <Composer
          class="ask-composer"
          label="Ask a question"
          fieldLabel="Question"
          rows={3}
          sendKey="mod-enter"
          placeholder={thread() ? "Ask a follow-up" : quote() ? "Ask about the selected text" : "Ask about this PR"}
          value={question()}
          onInput={setQuestion}
          onSubmit={() => void send()}
          submitLabel={thread() ? (queues() ? "Queue" : "Ask") : feedback.pending() ? "Asking…" : "Ask"}
          submitDisabled={(!thread() && feedback.pending()) || !question().trim()}
          footer={
            <p class="ask-composer-hint">
              <kbd>⌘↵</kbd> {thread() && queues() ? "queues" : "asks"}
            </p>
          }
          textareaRef={(element) => (box = element)}
          onKeyDown={(event) => {
            // ↑ in an empty box edits the last queued follow-up, as a chat's ↑ edits the last message.
            const last = queue()?.queued.at(-1);
            if (event.key === "ArrowUp" && !question() && last && thread()) {
              event.preventDefault();
              setEditing({ thread: thread()![0].id, id: last.id });
            }
          }}
        />
        </Show>
        </>
          }
        >
          {(id) => (
            <div class="ask-chat-view">
              {otherConversations()}
              <Show when={quote()}>{(q) => <Quote source={`Selected in ${q().from}`}>{q().text}</Quote>}</Show>
              <Show when={chats().find((c) => c.id === id())}>{(chat) => <AskChatView store={store} chat={chat()} />}</Show>
            </div>
          )}
        </Show>
        </div>
        </Show>
      </aside>
    </Show>
  );
}

/** A queued follow-up whose editor is open: its conversation, and its number in the queue. */
type Editing = { thread: number; id: number };

/**
 * The follow-ups queued in a conversation, under its answers (solid-chat's Queue): "Queued · 2", each
 * one's question cut to two lines until a click shows it whole, with Send now, which stops the answer
 * that runs and asks this one next, Edit, and Remove. When a failure or Stop paused the queue, it says
 * so, with Resume and Clear. `editing` is the follow-up whose editor is open, and `done` closes it.
 */
function AskQueueList(props: {
  store: PageStore;
  thread: number;
  queue: AskQueue;
  paused: string | null;
  editing: Editing | null;
  edit: (now: Editing) => void;
  done: () => void;
}) {
  const sending = createFeedback();
  return (
    <Queue
      label="Queued follow-ups"
      editLabel="Queued follow-up"
      items={props.queue.queued.map((item) => ({ id: item.id, text: item.question }))}
      paused={props.paused === null ? undefined : props.paused ? { reason: props.paused } : {}}
      onResume={() => props.store.resumeQueue(props.thread)}
      onClear={() => props.store.clearQueue(props.thread)}
      sendNowDisabled={sending.pending()}
      onSendNow={(id) =>
        void sending.run("Sending…", async () => {
          await props.store.sendQueuedNow(props.thread, id);
          return {};
        })
      }
      onRemove={(id) => props.store.removeQueued(props.thread, id)}
      editing={props.editing?.thread === props.thread ? props.editing.id : null}
      onEdit={(id) => props.edit({ thread: props.thread, id: id })}
      onSaveEdit={(id, text) => {
        props.store.editQueued(props.thread, id, text);
        props.done();
      }}
      onCancelEdit={props.done}
      footer={
        <>
          <FeedbackLine line={sending.line()} held={false} />
          <Show when={props.queue.saveFailed}>{(why) => <p class="w-hint ask-queue-note">Kept only until the page reloads: {why()}</p>}</Show>
        </>
      }
    />
  );
}

const PANEL_TABS: readonly { id: PanelTab; name: string }[] = [
  { id: "ask", name: "Ask" },
  { id: "pr", name: "PR" },
];

/** Ask | PR at the panel's top, as tabs: a click or Enter chooses one, and the arrow keys, Home, and
 * End move to and choose the other, as a tab list's keys do; only the chosen tab takes Tab's focus. */
function PanelTabs() {
  const buttons: Partial<Record<PanelTab, HTMLButtonElement>> = {};
  const choose = (id: PanelTab) => {
    setPanelTab(id);
    buttons[id]?.focus();
  };
  return (
    <div class="ask-tabs" role="tablist" aria-label="Ask panel">
      <For each={PANEL_TABS}>
        {(tab, i) => (
          <button
            type="button"
            role="tab"
            id={`ask-tab-${tab.id}`}
            class="ask-tab-button"
            aria-selected={panelTab() === tab.id ? "true" : "false"}
            aria-controls={`ask-panel-${tab.id}`}
            tabindex={panelTab() === tab.id ? 0 : -1}
            ref={(element: HTMLButtonElement) => (buttons[tab.id] = element)}
            onClick={() => setPanelTab(tab.id)}
            onKeyDown={(event) => {
              const last = PANEL_TABS.length - 1;
              const to = { ArrowRight: i() === last ? 0 : i() + 1, ArrowLeft: i() === 0 ? last : i() - 1, Home: 0, End: last }[event.key];
              if (to === undefined) return;
              event.preventDefault();
              choose(PANEL_TABS[to].id);
            }}
          >
            {tab.name}
          </button>
        )}
      </For>
    </div>
  );
}
