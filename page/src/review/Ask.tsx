import { createEffect, createSignal, For, onSettled, Show, untrack, useContext } from "solid-js";
import { Portal } from "@solidjs/web";
import { RailSlots } from "../rails";
import { Button, ChevronsLeftIcon, ChevronsRightIcon, IconButton, Markdown, ShieldIcon, createFeedback, FeedbackLine } from "solid-ditto";
import { AgentChat, AgentPicker, Composer, ComposerChip, CONTEXT_BUDGETS, EmptyState, ErrorNotice, Message, Quote, readableModel, Thread, type AgentChoices, type Ai } from "solid-ditto/chat";
import { overlayOpen, typing } from "../keys";
import { readPatch, showsLine } from "../patch";
import type { AskChat, AskChoice, Review } from "../protocol";
import { createSameMemo } from "../same";
import type { PageStore } from "../store";
import { aiName, answerMarkdown, ASK_AIS, TITLE } from "../text";
import { ASK_WIDTH, askWidth, fitAskWidth, type AskWidth } from "./askWidth";
import { EDIT_DRAFT } from "../DraftThread";
import { placeCommentBox } from "./commentBox";
import { PrTab } from "./PrTab";
import { canExplainAt, explainAt } from "./CodeExplain";
import { anchorText, readSelection, withQuote, type Anchor, type Rect, type Selected } from "./selection";

/** What the Ask panel shows: a new question, about text the user selected or about the whole review,
 * or Ask conversation `id` on eevee-chat, which AgentChat draws (AskChatView). */
type Current = { kind: "new"; quote: { text: string; from: string } | null } | { kind: "chat"; id: string };

/** The Ask panel's tabs: Ask, the conversation with Wooper's ask agent, and PR, what GitHub says of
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
 * right, which a click opens on the tab chosen last, and A on its Ask tab; Esc closes it, unless the
 * shown conversation takes it first, as its Stop. The handle on its left edge resizes it.
 */
export function createAsk(store: PageStore, quiet: () => boolean = () => false) {
  const [open, setOpen] = createSignal(false);
  const [current, setCurrent] = createSignal<Current>({ kind: "new", quote: null });
  const [queued, setQueued] = createSignal<{ question: string; quote: { text: string; from: string } } | null>(null);
  // Bumped each time the panel should put the focus in its question box.
  const [focusAsk, setFocusAsk] = createSignal(0);
  // A review with an Ask conversation whose turn runs or waits on the user opens with the panel on
  // that conversation, as the user left it.
  let looked = false;
  createEffect(
    () => {
      const shown = store.state.shown;
      if (!shown) return null;
      return [...shown.chats].reverse().find((c) => c.chat.status !== "idle")?.id ?? "";
    },
    (chat) => {
      if (chat === null || looked) return;
      looked = true;
      // Not over another panel at the right, such as a stack's, which the user opened.
      if (!chat || untrack(quiet)) return;
      setCurrent({ kind: "chat", id: chat });
      setOpen(true);
    },
  );
  // A job the user started from elsewhere on the page, such as Generate fixes, opens the panel on
  // its conversation.
  createEffect(store.chatToShow, (wanted) => {
    if (!wanted) return;
    setCurrent({ kind: "chat", id: wanted.chat });
    setPanelTab("ask");
    setOpen(true);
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

/** The anchor a conversation's `from` names when it is a line of the diff, "path:line" as anchorText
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
 * added to the review's message. A comment from Ask conversation `fromChat`'s answer, which an AI
 * wrote, is saved as from that chat, so submit marks it "AI comment (vetted)". Resolves with what it
 * did, in words, and the ID of the comment it added, or null for the message. */
async function saveDraft(
  store: PageStore,
  anchor: Anchor | null,
  quote: string | null,
  text: string,
  from?: { fromChat: string },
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
            <button type="button" class="ask-bar-button" onClick={ask}>
              Ask <kbd>A</kbd>
            </button>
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

/** The names of the jobs Wooper starts as chats that aren't the swarm's, by the chat's kind: the
 * change capture's and the fix agent's (src/swarm.rs CAPTURE, FIXES). */
const OWN_AGENTS = { capture: "Capture the change", fixes: "Fixes" };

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

/** `choice` compacting at `budget`, or at its AI's default without one. */
function withBudget(choice: AskChoice, budget: number | undefined): AskChoice {
  const { context_budget: _, ...rest } = choice;
  return budget === undefined ? rest : { ...rest, context_budget: budget };
}

/**
 * The picker by Send: Ditto's compact AgentPicker over the models `choice.ai` offers (ask-choices),
 * read when the AI changes and fetched again once when the list Wooper kept comes back stale.
 * Choosing a model, effort, or Fast calls onChoose; choosing another AI, onNewChat, since a
 * conversation can't move between AIs. Why a list couldn't be read goes to onError. Until the new
 * AI's list arrives, `choices` still holds the previous AI's, which AgentPicker counts as not loaded.
 */
function AskPicker(props: {
  store: PageStore;
  choice: AskChoice;
  onChoose(choice: AskChoice): void;
  onNewChat(ai: Ai): void;
  onError(message: string): void;
}) {
  const [choices, setChoices] = createSignal<AgentChoices | undefined>(undefined);
  const [loading, setLoading] = createSignal(false);
  const refreshed = new Set<Ai>();
  const list = async (ai: Ai, refresh: boolean) => {
    if (refresh) setLoading(true);
    try {
      const listed = await props.store.askChoices(ai, refresh);
      if (untrack(() => props.choice.ai) === ai) setChoices(listed);
      if (listed.stale && !refreshed.has(ai)) {
        refreshed.add(ai);
        void list(ai, true);
      }
    } catch (e) {
      props.onError(`Can't list ${aiName(ai)}'s models: ${e instanceof Error ? e.message : String(e)}`);
    } finally {
      if (refresh) setLoading(false);
    }
  };
  createEffect(
    () => props.choice.ai,
    (ai) => void list(ai, false),
  );
  // Wooper's ask model for the chat's AI, when the config names one; else the chat runs the AI's
  // own default, which the picker's Default row names when given none.
  const defaultModel = () => {
    const model = props.store.state.shown?.ask_models[props.choice.ai];
    return model === undefined ? undefined : { label: "Wooper's ask model", description: model };
  };
  return (
    <AgentPicker
      variant="compact"
      ais={ASK_AIS}
      choice={props.choice}
      choices={choices()}
      loading={loading()}
      onChoose={props.onChoose}
      onNewChat={props.onNewChat}
      onRefresh={() => void list(untrack(() => props.choice.ai), true)}
      defaultModel={defaultModel()}
    />
  );
}

/** What a conversation's agent may do in each AI's ask mode on this Mac. */
const ASK_MODES: Record<string, { label: string; title: string }> = {
  claude: { label: "Auto", title: "Claude Code's auto mode: it runs what the mode judges safe and asks you about the rest." },
  devin: { label: "Smart", title: "Devin's smart mode: it runs what the mode judges safe and refuses the rest." },
  codex: { label: "Workspace", title: "Codex's workspace-write sandbox: its commands write only in the review's workspace and run without asking, and one the sandbox blocks fails." },
};

/** What the agent may do at each level eevee names. */
const LEVELS: Record<string, { label: string; title: string }> = {
  full: { label: "Full", title: "It runs without asking." },
  auto: { label: "Auto", title: "It runs what its mode judges safe." },
  ask: { label: "Ask", title: "Each call its mode won't run on its own waits for your answer." },
};

/**
 * The chip on the left of a conversation's composer: how its agent runs, with what that lets it
 * do as the tooltip. On this Mac, an ask runs in its AI's ask mode, named as that AI names it, and
 * a job at its own level, such as the fix agent's fixes_level; on the provider its review ran on,
 * in an environment there. Nothing on the page changes it (AGENTS.md, "Why `ask` has no
 * confirmation"), so the chip offers no menu.
 */
export function levelChip(chat: Pick<AskChat, "agent" | "level" | "place">): { label: string; title: string } {
  const level = LEVELS[chat.level] ?? { label: chat.level, title: "" };
  if (chat.place === "provider")
    return {
      label: `${level.label}, in the review's sandbox`,
      title: `${level.title} It runs in an environment on the provider the review ran on, which has no GitHub login and reaches only the work network.`,
    };
  const mode = chat.level === "auto" ? ASK_MODES[chat.agent] : undefined;
  const local = chat.level === "full" ? { ...level, title: "It runs without asking, but for the commands and files Wooper refuses on this Mac." } : level;
  return mode ? { label: mode.label, title: `${mode.title} It reads GitHub only through Wooper.` } : local;
}

/**
 * An Ask conversation on eevee-chat (src/ask_chat.rs): AgentChat draws the chat wooper show read,
 * with its composer, queue, Stop, and the approvals and questions its agent's mode asks about, whose
 * answers go through Prompting Time's confirmation (answer-approval). Once its turn ended with an
 * answer, the answer adds as a draft comment on the line the conversation's quote sits on, or to the
 * review's message, as an ask's does, unless `drafts` is false, as on a failed review's screen,
 * which has no drafts. Why Wooper refused an action shows under it.
 */
export function AskChatView(props: { store: PageStore; chat: AskChat; drafts?: boolean; onNewChat?(ai: Ai): void }) {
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
  // AgentChat draws the newest 80 rows of the chat, and asks for the items before the window Wooper
  // read as the reader scrolls up past them.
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
  // A question's conversation chooses its model, effort, and budget, one from before Wooper recorded
  // its `ai` for the AI it runs on, which ask-choose records; a job's keeps what its job started
  // with, as does a question whose AI Wooper doesn't know, which has no choice.
  const question = () => (props.chat.kind ?? "ask") === "ask";
  const choice = () => (question() ? props.chat.choice : undefined);
  const choose = (choice: AskChoice) => go(() => props.store.askChoose(props.chat.id, choice));
  // Another AI takes a new conversation: the review's next one starts on it.
  const newChat = (ai: Ai) =>
    go(async () => {
      await props.store.askChoose(null, { ai });
      props.onNewChat?.(ai);
    });
  const chip = () => levelChip(props.chat);
  // A conversation that can't choose names its AI, model, and effort as the picker's face would.
  const model = () => {
    const { ai, model, effort } = props.chat.choice ?? { ai: props.chat.agent };
    return [aiName(ai), model && readableModel(model), effort && effort.charAt(0).toUpperCase() + effort.slice(1)].filter(Boolean).join(" · ");
  };
  return (
    <>
      <AgentChat
        class="ask-chat"
        state={props.chat.chat}
        actions={actions}
        hasOlder={props.chat.chat.has_older}
        onLoadOlder={() => on().loadOlder()}
        label="Ask a follow-up"
        renderText={(text) => <Markdown content={answerMarkdown(text())} />}
        composerToolbar={
          <ComposerChip icon={<ShieldIcon />} label={`Permissions: ${chip().label}`} title={chip().title}>
            {chip().label}
          </ComposerChip>
        }
        contextBudgets={choice() ? CONTEXT_BUDGETS[choice()!.ai] : undefined}
        contextBudget={props.chat.choice?.context_budget}
        onContextBudget={(budget) => choose(withBudget(choice()!, budget))}
        composerToolbarEnd={
          <Show when={question()}>
            <Show
              when={choice()}
              fallback={
                <span class="ask-model-fixed" title="Start a new conversation to choose its model">
                  {model()}
                </span>
              }
            >
              {(choice) => <AskPicker store={props.store} choice={choice()} onChoose={choose} onNewChat={newChat} onError={setRefused} />}
            </Show>
          </Show>
        }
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
      <Show when={refused()}>{(why) => <ErrorNotice title="Wooper refused that">{why()}</ErrorNotice>}</Show>
    </>
  );
}

/** A chat's name in Other conversations: a job's by what it does, as a swarm agent's by its angle's
 * title, and a question's by its first message, cut to a line, which Wooper names when the items the
 * page holds leave it out. */
export function chatName(chat: AskChat): string {
  if (chat.kind === "capture") return OWN_AGENTS.capture;
  if (chat.kind === "fixes") return OWN_AGENTS.fixes;
  if (chat.kind === "swarm") return `Swarm · ${ANGLE_TITLES[chat.angle ?? ""] ?? chat.angle ?? "agent"}`;
  const first = chat.chat.has_older ? chat.first_message : chat.chat.items.find((i) => i.kind === "user")?.text;
  return first ? first.split("\n")[0] : "A conversation";
}

/** What Other conversations says of a chat: how many messages, and what its turn does. Of a long chat
 * the page holds only the newest items, so it counts the questions in those, and says more came before. */
function chatLabel(chat: AskChat): string {
  const count = chat.chat.items.filter((i) => i.kind === "user").length;
  const word = { idle: "", waiting: "waiting…", running: "asking…", needs_you: "needs you", stopping: "stopping…" }[chat.chat.status];
  const messages = chat.chat.has_older ? `${count}+ questions` : count === 1 ? "1 question" : `${count} questions`;
  return word ? `${messages} · ${word}` : messages;
}

/** What a new question the panel sends is about: text the user selected, or the whole review. */
type About = { quote: string; from: string } | null;

/** The Ask panel at the review's right: a conversation with Wooper's ask agent about this PR, which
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
  // A new read of the review brings new objects for the same chats; the ones that are equal stay as
  // they were, so a conversation isn't drawn again, which would scroll the panel and lose a selection in it.
  const chats = createSameMemo(() => store.state.shown?.chats ?? []);
  const shownChat = () => {
    const now = props.ask.current();
    return now.kind === "chat" ? chats().find((c) => c.id === now.id) ?? null : null;
  };
  const [question, setQuestion] = createSignal("");
  // The question that runs, shown in the panel while it does, or after it failed.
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
  let box: HTMLTextAreaElement | undefined;
  const quote = () => {
    const now = props.ask.current();
    if (now.kind === "new") return now.quote;
    const chat = shownChat();
    return chat?.quote ? { text: chat.quote, from: chat.from ?? "the review" } : null;
  };
  const otherChats = () => chats().filter((c) => c.id !== shownChat()?.id);
  // What a new question starts with, from its composer's picker (ask-choose without --chat).
  const [pickError, setPickError] = createSignal<string | null>(null);
  const chooseNext = (choice: AskChoice) => {
    setPickError(null);
    store.askChoose(null, choice).catch((e: unknown) => setPickError(e instanceof Error ? e.message : String(e)));
  };

  /** Sends the question in the box, or `asked` in its place, as a question queued from elsewhere: in
   * the shown conversation, or as a new one, which the panel then shows. A new question refused before
   * wooper ask started it goes back in the box, to send again. */
  async function send(asked?: string) {
    const text = (asked ?? untrack(question)).trim();
    if (!text) return;
    const now = untrack(props.ask.current);
    if (now.kind === "chat") {
      setQuestion("");
      void store.chat(now.id).send(text).catch(() => setQuestion(text));
      return;
    }
    if (feedback.busy()) return;
    const about: About = now.quote ? { quote: now.quote.text, from: now.quote.from } : null;
    setAsked(text);
    setQuestion("");
    let failed = true;
    await feedback.run("Asking…", async () => {
      const started = await store.askInPanel(text, about);
      failed = false;
      props.ask.setCurrent({ kind: "chat", id: started.chat });
      return {};
    });
    if (failed) setQuestion(text);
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
  // Another conversation, or a new question, starts without the last one's pending or failed line.
  createEffect(
    () => props.ask.current(),
    () => {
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

  // The conversations not shown.
  const otherConversations = () => (
    <Show when={otherChats().length > 0}>
      <details class="ask-others">
        <summary>Other conversations · {otherChats().length}</summary>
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
        </ul>
      </details>
    </Show>
  );

  // Esc and » fold the panel and give the focus to its rail, which opens it again, rather than
  // leaving it on the page's body, where the panel was.
  let refocus = false;
  const fold = () => {
    refocus = true;
    props.ask.close();
  };
  const rail = () => (
    <button
      type="button"
      class="ask-rail"
      aria-expanded="false"
      title="Open the Ask panel (A opens its Ask tab)"
      onClick={() => props.ask.unfold()}
      ref={(button: HTMLButtonElement) => {
        if (!refocus) return;
        refocus = false;
        queueMicrotask(() => button.focus());
      }}
    >
      <ChevronsLeftIcon />
      <span class="ask-rail-label">Ask · PR · A</span>
    </button>
  );
  // In a narrow page the rail sits in the page's own rail (RailSlots).
  const railSlots = useContext(RailSlots);
  return (
    <Show
      when={props.ask.open()}
      fallback={
        <Show when={railSlots.ask()} keyed fallback={rail()}>
          {(slot: HTMLElement) => <Portal mount={slot}>{rail()}</Portal>}
        </Show>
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
          // The selection bar, the Comment box, the find bar, and a conversation's Stop take their Esc
          // before it gets here.
          fold();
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
          <IconButton label="Fold the Ask panel" onClick={fold}>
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
          <Show when={feedback.line() ? asked() : null}>
            {(text) => (
              <Message role="user">
                <p class="sc-plain">{text()}</p>
              </Message>
            )}
          </Show>
          <FeedbackLine line={feedback.line()} held={false} />
          <FeedbackLine line={swarming.line()} held={false} />
          <Show when={!quote() && !asked()}>
            <EmptyState>
              {/* A narrow pane's panel covers the review, where no text can be selected, so the hint hides there (review.css). */}
              Ask anything about this {store.isLocal() ? "work" : "pull request"}<span class="ask-select-hint">, or select text in the review and press A</span>. {TITLE}'s agent answers from the review's record.
              <Show when={!store.isLocal()}> Swarm starts agents that each try to break the PR from one angle, as many as Settings sets.</Show> Nothing posts.
            </EmptyState>
          </Show>
        </Thread>
        {/* ⌘↵ sends, as everywhere on the page; plain Enter types a newline, so the footer names the key,
            as the page's other buttons show theirs, since the box's send button is an icon. The picker
            by Send chooses what the new conversation starts with. */}
        <Composer
          class="ask-composer"
          label="Ask a question"
          fieldLabel="Question"
          rows={3}
          sendKey="mod-enter"
          placeholder={quote() ? "Ask about the selected text" : store.isLocal() ? "Ask about this work" : "Ask about this PR"}
          value={question()}
          onInput={setQuestion}
          onSubmit={() => void send()}
          submitLabel={feedback.pending() ? "Asking…" : "Ask"}
          submitDisabled={feedback.pending() || !question().trim()}
          footer={
            <p class="ask-composer-hint">
              <kbd>⌘↵</kbd> asks
            </p>
          }
          textareaRef={(element) => (box = element)}
          toolbarEnd={
            <Show when={store.state.shown?.next_choice}>
              {(next) => <AskPicker store={store} choice={next()} onChoose={chooseNext} onNewChat={(ai) => chooseNext({ ai })} onError={setPickError} />}
            </Show>
          }
          notice={<Show when={pickError()}>{(why) => <ErrorNotice title="Wooper refused that">{why()}</ErrorNotice>}</Show>}
        />
        </>
          }
        >
          {(id) => (
            <div class="ask-chat-view">
              {otherConversations()}
              <Show when={quote()}>{(q) => <Quote source={`Selected in ${q().from}`}>{q().text}</Quote>}</Show>
              <Show when={chats().find((c) => c.id === id())}>{(chat) => <AskChatView store={store} chat={chat()} onNewChat={() => props.ask.ask(null)} />}</Show>
            </div>
          )}
        </Show>
        </div>
        </Show>
      </aside>
    </Show>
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
