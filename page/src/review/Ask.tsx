import { createEffect, createMemo, createSignal, For, onSettled, Show, untrack } from "solid-js";
import { Button, ChevronsLeftIcon, ChevronsRightIcon, IconButton, Markdown } from "@prompting-time/ui";
import { createFeedback, FeedbackLine } from "../feedback";
import { readPatch, showsLine } from "../patch";
import { VETTED, type Ask, type Review } from "../protocol";
import { askThreads, type PageStore } from "../store";
import { TITLE } from "../text";
import { ASK_WIDTH, askWidth, fitAskWidth, type AskWidth } from "./askWidth";
import { anchorText, readSelection, withQuote, type Anchor, type Selected } from "./selection";

/** What the Ask panel shows: a new question, about text the user selected or about the whole review,
 * or the conversation ask `id` started, where the next question follows up. */
type Current = { kind: "new"; quote: { text: string; from: string } | null } | { kind: "thread"; id: number };

/**
 * The Ask panel and the selection bar of one open review. Selecting text in the review, in its prose,
 * its findings, or its diff's code, shows a bar at the selection with Ask (A) and Comment (C); Esc
 * closes it. Ask opens the panel on a new question quoting the selection and where it sits; Comment
 * opens a box at the selection that saves a draft comment on the selected line of the diff, or for
 * prose adds the quote and the comment to the review's message. The panel folds to a rail on the
 * right, which a click or A opens; Esc closes it. The handle on its left edge resizes it.
 */
export function createAsk(store: PageStore) {
  const [open, setOpen] = createSignal(false);
  const [current, setCurrent] = createSignal<Current>({ kind: "new", quote: null });
  // Bumped each time the panel should put the focus in its question box.
  const [focusAsk, setFocusAsk] = createSignal(0);
  return {
    open,
    current,
    setCurrent,
    focusAsk,
    close: () => setOpen(false),
    /** Opens the panel on a new question about `selected`, or about the whole review. */
    ask(selected: Selected | null) {
      setCurrent({ kind: "new", quote: selected ? { text: selected.text, from: anchorText(selected.anchor) } : null });
      setOpen(true);
      setFocusAsk((n) => n + 1);
    },
    /** Opens the panel as it was. */
    show() {
      setOpen(true);
      setFocusAsk((n) => n + 1);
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

/** One answer in a conversation, with Add as draft comment, which saves it on the conversation's line of
 * the diff, or else in the review's message under its quote, either way marked as the answer to this
 * ask. */
function AnswerItem(props: { store: PageStore; ask: Ask; quote: string | null; from: string | null }) {
  const feedback = createFeedback();
  const anchor = () => codeAnchor(props.store.state.review!, props.from);
  return (
    <div class="ask-answer">
      <p class="ask-question">{props.ask.question}</p>
      <div class="ask-answer-text">
        <Markdown content={props.ask.answer} />
      </div>
      <Show when={!props.store.locked()}>
        <div class="w-thread-actions">
          <Button
            disabled={feedback.pending()}
            onClick={() => void feedback.run("Adding the answer as a draft…", async () => ({ text: await saveDraft(props.store, anchor(), props.quote, props.ask.answer, props.ask.id) }))}
          >
            {anchor() ? `Add as draft comment on ${anchor()!.path.split("/").at(-1)}:${anchor()!.line}` : "Add to the review's message"}
          </Button>
        </div>
      </Show>
      <FeedbackLine feedback={feedback} held={false} />
    </div>
  );
}

/**
 * The handle on the Ask panel's left edge, a separator that resizes the panel: drag it, or focus it
 * and press ← to widen the panel and → to narrow it a step at a time (Shift for four steps), Home for
 * its narrowest and End for its widest; a double-click puts it back at its first width. The panel
 * stays between 320 pixels and 70% of the window, and keeps the width for the next review.
 */
function ResizeHandle(props: { width: AskWidth; shown: () => number; max: () => number }) {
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
      aria-label="Resize the Ask panel"
      aria-controls="ask-panel"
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
  const threads = createMemo(() => askThreads(store.state.shown?.asks ?? [], store.state.asked));
  const [question, setQuestion] = createSignal("");
  // The question that runs, shown in the conversation while it does, or after it failed.
  const [asked, setAsked] = createSignal<string | null>(null);
  const feedback = createFeedback();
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
    const about = now.kind === "thread" ? { thread: now.id } : now.quote ? { quote: now.quote.text, from: now.quote.from } : null;
    setAsked(text);
    setQuestion("");
    let failed = true;
    await feedback.run("Asking…", async () => {
      const saved = await store.askInPanel(text, about);
      failed = false;
      props.ask.setCurrent({ kind: "thread", id: saved.thread });
      return {};
    });
    // A failed question goes back in the box, to send again.
    if (failed) setQuestion(text);
    else setAsked(null);
  }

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

  return (
    <Show
      when={props.ask.open()}
      fallback={
        <button type="button" class="ask-rail" aria-expanded="false" title="Ask about this PR (A)" onClick={() => props.ask.show()}>
          <ChevronsLeftIcon />
          <span class="ask-rail-label">Ask about this PR · A</span>
        </button>
      }
    >
      <aside
        id="ask-panel"
        class="ask-panel"
        aria-label="Ask about this PR"
        style={{ "--ask-width": `${shownWidth()}px` }}
        onKeyDown={(event) => {
          if (event.key === "Escape" && !event.defaultPrevented) {
            event.preventDefault();
            props.ask.close();
          }
        }}
      >
        <ResizeHandle width={width} shown={shownWidth} max={maxWidth} />
        <header class="ask-panel-head">
          <span class="ask-panel-title">Ask about this PR</span>
          <Show when={props.ask.current().kind === "thread" || quote()}>
            <Button onClick={() => props.ask.ask(null)}>New question</Button>
          </Show>
          <IconButton label="Fold the Ask panel" onClick={() => props.ask.close()}>
            <ChevronsRightIcon />
          </IconButton>
        </header>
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
                        <span class="walk-count">{t.length === 1 ? "1 question" : `${t.length} questions`}</span>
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
                {(item) => <AnswerItem store={store} ask={item()} quote={thread()?.[0].quote ?? null} from={thread()?.[0].from ?? null} />}
              </Show>
            )}
          </For>
          <Show when={feedback.line() ? asked() : null}>{(text) => <p class="ask-question">{text()}</p>}</Show>
          <FeedbackLine feedback={feedback} held={false} />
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
      </aside>
    </Show>
  );
}
