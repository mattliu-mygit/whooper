import { createEffect, createMemo, createSignal, For, Match, onCleanup, onSettled, Show, Switch, untrack } from "solid-js";
import { Button, ChevronsLeftIcon, ChevronsRightIcon, IconButton, Markdown } from "@prompting-time/ui";
import { createFeedback, FeedbackLine, LineView, SLOW_MS } from "../feedback";
import { readPatch, showsLine } from "../patch";
import { askStatus, VETTED, type Ask, type Review } from "../protocol";
import { createSameMemo } from "../same";
import { askThreads, type PageStore } from "../store";
import { TITLE } from "../text";
import { ASK_WIDTH, askWidth, fitAskWidth, type AskWidth } from "./askWidth";
import { PrTab } from "./PrTab";
import { anchorText, readSelection, withQuote, type Anchor, type Selected } from "./selection";

/** What the Ask panel shows: a new question, about text the user selected or about the whole review,
 * or the conversation ask `id` started, where the next question follows up. */
type Current = { kind: "new"; quote: { text: string; from: string } | null } | { kind: "thread"; id: number };

/** The Ask panel's tabs: Ask, the conversation with the review's agent, and PR, what GitHub says of
 * the pull request (PrTab). */
export type PanelTab = "ask" | "pr";

/** The tab every review's Ask panel opens on: the one chosen last while the page stays loaded. */
export const [panelTab, setPanelTab] = createSignal<PanelTab>("ask");

/**
 * The Ask panel and the selection bar of one open review. Selecting text in the review, in its prose,
 * its findings, or its diff's code, shows a bar at the selection with Ask (A) and Comment (C); Esc
 * closes it. Ask opens the panel on a new question quoting the selection and where it sits; Comment
 * opens a box at the selection that saves a draft comment on the selected line of the diff, or for
 * prose adds the quote and the comment to the review's message. The panel folds to a rail on the
 * right, which a click opens on the tab chosen last, and A on its Ask tab; Esc closes it. The handle
 * on its left edge resizes it.
 */
export function createAsk(store: PageStore, quiet: () => boolean = () => false) {
  const [open, setOpen] = createSignal(false);
  const [current, setCurrent] = createSignal<Current>({ kind: "new", quote: null });
  // Bumped each time the panel should put the focus in its question box.
  const [focusAsk, setFocusAsk] = createSignal(0);
  // A review whose newest ask has no answer, as one still being answered or one interrupted or failed
  // while the user was away, opens with the panel on that conversation, as the user left it.
  let looked = false;
  createEffect(
    () => {
      const asks = store.state.shown?.asks;
      if (!asks) return null;
      const newest = asks.reduce<Ask | null>((last, ask) => (last && last.id > ask.id ? last : ask), null);
      return { unanswered: newest && askStatus(newest) !== "answered" ? newest.thread : null };
    },
    (read) => {
      if (!read || looked) return;
      looked = true;
      // Not over another panel at the right, such as a stack's, which the user opened.
      if (read.unanswered === null || untrack(quiet)) return;
      setCurrent({ kind: "thread", id: read.unanswered });
      setOpen(true);
    },
  );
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

const typing = (event: KeyboardEvent) =>
  event.target instanceof HTMLElement && (event.target.isContentEditable || ["INPUT", "TEXTAREA", "SELECT"].includes(event.target.tagName));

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
 * added to the review's message. Text from ask `fromAsk`'s answer, which an AI wrote, is saved as from
 * that ask, so submit marks the comment "AI comment (vetted)"; in the message, which is one text the
 * user edits, the page writes that line before the answer's block itself. Resolves with what it did,
 * in words. */
async function saveDraft(store: PageStore, anchor: Anchor | null, quote: string | null, text: string, fromAsk?: number): Promise<string> {
  if (anchor?.kind === "code") {
    await store.changeDraft({ op: "add", path: anchor.path, side: anchor.side, line: anchor.line, text: text.trim(), fromAsk });
    return `Added a draft comment on ${anchorText(anchor)}. It goes out only when you submit the review.`;
  }
  const message = store.state.review!.drafts.message;
  const added = quote ? withQuote("", quote, text) : text.trim();
  const block = fromAsk === undefined ? added : `${VETTED}\n\n${added}`;
  await store.changeDraft({ op: "message", text: [message.trim(), block].filter(Boolean).join("\n\n") });
  return "Added to the review's message. It goes out only when you submit the review.";
}

/** The bar at a selection, and the Comment box it opens, over the review in `root`. */
export function SelectionBar(props: { ask: AskState; root: () => HTMLElement | undefined }) {
  const store = props.ask.store;
  const [selected, setSelected] = createSignal<Selected | null>(null);
  const [commenting, setCommenting] = createSignal<Selected | null>(null);
  const [words, setWords] = createSignal("");
  const feedback = createFeedback();
  // The plain copies decide in event handlers, since a signal's write shows only at its next flush.
  let shown: Selected | null = null;
  let boxOpen = false;
  const show = (next: Selected | null) => {
    shown = next;
    setSelected(next);
  };
  const closeBox = () => {
    boxOpen = false;
    setCommenting(null);
    setWords("");
    feedback.clear();
  };
  const ask = () => {
    const quote = shown;
    show(null);
    props.ask.ask(quote);
  };
  const comment = () => {
    if (!shown || store.locked()) return;
    boxOpen = true;
    setCommenting(shown);
    show(null);
  };
  const dismiss = () => {
    show(null);
    document.getSelection()?.removeAllRanges();
  };
  async function save() {
    const at = untrack(commenting);
    const text = untrack(words);
    if (!at || !text.trim() || feedback.busy()) return;
    await feedback.run(at.anchor.kind === "code" ? "Saving the draft comment…" : "Adding to the review's message…", async () => {
      const said = await saveDraft(store, at.anchor, at.anchor.kind === "code" ? null : at.text, text);
      setWords("");
      return { text: said };
    });
  }

  onSettled(() => {
    // After the mouse or the keyboard selects, once the selection settles; a drag in progress shows nothing.
    const settle = () =>
      setTimeout(() => {
        const root = props.root();
        if (!root || boxOpen) return;
        show(readSelection(root));
      });
    const changed = () => {
      const root = props.root();
      if (shown && root && !readSelection(root)) show(null);
    };
    const keys = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.metaKey || event.ctrlKey || event.altKey) return;
      if (event.key === "Escape" && (shown || boxOpen)) {
        event.preventDefault();
        event.stopPropagation();
        if (boxOpen) closeBox();
        else dismiss();
        return;
      }
      if (typing(event) || document.querySelector('[role="dialog"]:not(.ask-comment), [role="menu"]:not([hidden])')?.checkVisibility?.()) return;
      const key = event.key.toLowerCase();
      if (key === "a" && !boxOpen) {
        event.preventDefault();
        if (shown) ask();
        else props.ask.show();
      } else if (key === "c" && shown && !store.locked()) {
        event.preventDefault();
        comment();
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
    return () => {
      document.removeEventListener("mouseup", up);
      document.removeEventListener("keyup", up);
      document.removeEventListener("selectionchange", changed);
      document.removeEventListener("keydown", keys, true);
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
          </div>
        )}
      </Show>
      <Show when={commenting()}>
        {(at) => (
          <div class="ask-comment" role="dialog" aria-label={at().anchor.kind === "code" ? `Comment on ${anchorText(at().anchor)}` : "Add to the review's message"} style={place(at().rect, 220)}>
            <p class="ask-comment-head">{at().anchor.kind === "code" ? `Draft comment on ${anchorText(at().anchor)}` : `Add to the review's message, quoting ${at().anchor.kind === "prose" ? (at().anchor as { from: string }).from : ""}`}</p>
            <blockquote class="ask-quote">{at().text}</blockquote>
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
            <FeedbackLine feedback={feedback} held={false} />
          </div>
        )}
      </Show>
    </>
  );
}

/** "Asking…" for an ask whose record says it is being answered, with "still working" once SLOW_MS
 * passed since it started, as an ask the user left and came back to has. */
function AskingLine(props: { startedAt: string | undefined }) {
  const left = untrack(() => (Date.parse(props.startedAt ?? "") || Date.now()) + SLOW_MS - Date.now());
  const [slow, setSlow] = createSignal(left <= 0);
  if (left > 0) {
    const timer = setTimeout(() => setSlow(true), left);
    onCleanup(() => clearTimeout(timer));
  }
  return <LineView line={{ pending: "Asking…", slow: slow() }} held={false} />;
}

/** One question in a conversation, as its saved ask stands: its answer, with Add as draft comment,
 * which saves it on the conversation's line of the diff, or else in the review's message under its
 * quote, either way marked as the answer to this ask; the answer so far as the agent writes it, over
 * "Asking…", while whooper ask answers it; or "Interrupted" or "Failed:" in red, under what the answer
 * got to, with Retry, which asks it again in place. */
function AskItem(props: { store: PageStore; ask: Ask; quote: string | null; from: string | null }) {
  const feedback = createFeedback();
  const retry = createFeedback();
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
        <div class="ask-answer-text ask-partial">
          <Markdown content={text()} />
        </div>
      )}
    </Show>
  );
  const retryButton = () => (
    <div class="w-thread-actions">
      <Button onClick={again}>Retry</Button>
    </div>
  );
  return (
    <div class="ask-answer">
      <p class="ask-question">{props.ask.question}</p>
      <Switch>
        <Match when={retry.pending()}>
          <FeedbackLine feedback={retry} held={false} />
        </Match>
        <Match when={status() === "answered"}>
          <div class="ask-answer-text">
            <Markdown content={props.ask.answer ?? ""} />
          </div>
          <Show when={!props.store.locked()}>
            <div class="w-thread-actions">
              <Button
                disabled={feedback.pending()}
                onClick={() =>
                  void feedback.run("Adding the answer as a draft…", async () => ({
                    text: await saveDraft(props.store, anchor(), props.quote, props.ask.answer ?? "", props.ask.id),
                  }))
                }
              >
                {anchor() ? `Add as draft comment on ${anchor()!.path.split("/").at(-1)}:${anchor()!.line}` : "Add to the review's message"}
              </Button>
            </div>
          </Show>
          <FeedbackLine feedback={feedback} held={false} />
        </Match>
        <Match when={status() === "asking"}>
          {partial()}
          <AskingLine startedAt={props.ask.started_at} />
        </Match>
        <Match when={status() === "interrupted"}>
          {partial()}
          <p class="w-failed-line" role="alert">
            <strong class="w-failed">Interrupted: the answer didn't finish.</strong>
          </p>
          {retryButton()}
        </Match>
        <Match when={status() === "failed"}>
          {partial()}
          <LineView line={{ failed: props.ask.error || "whooper ask gave no answer." }} held={false} />
          {retryButton()}
        </Match>
      </Switch>
      <Show when={!retry.pending() && props.ask.started_at === retried && status() !== "answered"}>
        <FeedbackLine feedback={retry} held={false} />
      </Show>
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
function otherLabel(thread: Ask[]): string {
  const count = thread.length === 1 ? "1 question" : `${thread.length} questions`;
  const last = askStatus(thread[thread.length - 1]);
  const word = { asking: "asking…", interrupted: "interrupted", failed: "failed", answered: "" }[last];
  return word ? `${count} · ${word}` : count;
}

/** What a question the panel sends is about: text the user selected, a conversation it follows up,
 * or the whole review. */
type About = { quote: string; from: string } | { thread: number } | null;

/** The Ask panel at the review's right: a conversation with the review's agent about this PR, which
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
  const [question, setQuestion] = createSignal("");
  // The question that runs, shown in the conversation while it does, or after it failed.
  const [asked, setAsked] = createSignal<string | null>(null);
  const feedback = createFeedback();
  // The question sent and not yet answered, with the asks the review had then, until whooper ask's
  // record of it, which it writes as it starts, arrives with a read of the review: from then the
  // record shows the question and how it goes, as it does after the user leaves and comes back.
  const [sending, setSending] = createSignal<{ text: string; about: About; before: ReadonlySet<number> } | null>(null);
  const arrived = createMemo(() => {
    const now = sending();
    if (!now) return null;
    const about = now.about;
    return (
      threads()
        .flat()
        .find(
          (a) =>
            !now.before.has(a.id) &&
            a.question === now.text &&
            (about && "thread" in about ? a.thread === about.thread : a.thread === a.id && (a.quote ?? null) === (about?.quote ?? null)),
        ) ?? null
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
    const first = thread()?.[0];
    return first?.quote ? { text: first.quote, from: first.from ?? "the review" } : null;
  };
  const others = () => threads().filter((t) => t !== thread());

  async function send() {
    const text = untrack(question).trim();
    if (!text || feedback.busy()) return;
    const now = untrack(props.ask.current);
    const about: About = now.kind === "thread" ? { thread: now.id } : now.quote ? { quote: now.quote.text, from: now.quote.from } : null;
    setSending({ text, about, before: new Set(untrack(threads).flat().map((a) => a.id)) });
    setAsked(text);
    setQuestion("");
    let failed = true;
    await feedback.run("Asking…", async () => {
      const saved = await store.askInPanel(text, about);
      failed = false;
      props.ask.setCurrent({ kind: "thread", id: saved.thread });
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
          if (event.key === "Escape" && !event.defaultPrevented) {
            event.preventDefault();
            props.ask.close();
          }
        }}
      >
        <ResizeHandle width={width} shown={shownWidth} max={maxWidth} label="Resize the Ask panel" controls="ask-panel" />
        <header class="ask-panel-head">
          <PanelTabs />
          <span class="w-spacer" />
          <Show when={panelTab() === "ask" && (props.ask.current().kind === "thread" || quote())}>
            <Button onClick={() => props.ask.ask(null)}>New question</Button>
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
        <div class="ask-panel-body">
          <Show when={others().length > 0}>
            <details class="ask-others">
              <summary>Other conversations · {others().length}</summary>
              <ul>
                <For each={others()}>
                  {(t) => (
                    <li>
                      <button type="button" class="ask-other" onClick={() => props.ask.setCurrent({ kind: "thread", id: t[0].id })}>
                        <span class="ask-other-text">{t[0].question}</span>
                        <span class="walk-count">{otherLabel(t)}</span>
                      </button>
                    </li>
                  )}
                </For>
              </ul>
            </details>
          </Show>
          <Show when={quote()}>
            {(q) => (
              <figure class="ask-context">
                <figcaption>Selected in {q().from}</figcaption>
                <blockquote class="ask-quote">{q().text}</blockquote>
              </figure>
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
          <Show when={!arrived()}>
            <Show when={feedback.line() ? asked() : null}>{(text) => <p class="ask-question">{text()}</p>}</Show>
            <FeedbackLine feedback={feedback} held={false} />
          </Show>
          <Show when={!thread() && !quote() && !asked()}>
            <p class="w-hint">Ask anything about this pull request, or select text in the review and press A. {TITLE}'s agent answers from the review's record. Nothing posts.</p>
          </Show>
        </div>
        <form
          class="ask-composer"
          onSubmit={(event) => {
            event.preventDefault();
            void send();
          }}
        >
          <textarea
            class="w-textarea"
            aria-label="Question"
            rows={3}
            placeholder={thread() ? "Ask a follow-up" : quote() ? "Ask about the selected text" : "Ask about this PR"}
            value={question()}
            ref={(element: HTMLTextAreaElement) => {
              box = element;
            }}
            onInput={(event) => setQuestion(event.currentTarget.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) {
                event.preventDefault();
                void send();
              }
            }}
          />
          <div class="w-thread-actions">
            <Button type="submit" variant="primary" disabled={feedback.pending() || !question().trim()}>
              {feedback.pending() ? "Asking…" : "Ask"} <kbd>⌘↵</kbd>
            </Button>
          </div>
        </form>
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
