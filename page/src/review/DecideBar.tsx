import { createEffect, createUniqueId, onSettled, Show, untrack } from "solid-js";
import { Button, Textarea } from "solid-ditto";
import { createDecision, SubmitRefusal } from "../decision";
import { overlayOpen, typing } from "../keys";
import { draftFindings, threadReplies, type PageStore } from "../store";
import { plural } from "../text";
import { MessageMarkers } from "./answerDrafts";
import { FixesLine } from "./Fixes";

/**
 * The review's decision in the walkthrough: Comment or Approve, which whooper-draft saves at once, the
 * review's message, which it saves when the box loses focus, and Submit review, which Prompting Time
 * confirms first, as the diff's submit bar does; a refusal shows why, and one that a flag lets through
 * offers that flag's button. It waits as one button in the corner, "Decide" with the drafts' counts,
 * until you click it or reach the end of the walkthrough. Hide, or d, folds the bar back to that
 * button, and d or the button opens it again; the message typed so far stays. A refusal or an error
 * opens it, since a folded bar would hide what to do next. Either way it says what the last Discard
 * did, since that card is gone.
 */
export function DecideBar(props: { store: PageStore; active: boolean; open: boolean; onOpen(): void; onHide(): void; onEditDrafts(): void }) {
  const store = props.store;
  const decision = createDecision(store);
  const { busy, error, event, withFixes } = decision;
  const total = () => draftFindings(store.state.review!).length + threadReplies(store.state.review!).length;
  const name = () => `decide-${store.state.review!.run_id}`;
  const nothingId = createUniqueId();
  let bar: HTMLDivElement | undefined;
  let corner: HTMLButtonElement | undefined;
  /** Opens the bar or folds it to the Decide button; with `focus`, the focus goes to the bar's choice
   * or to the button, so the keyboard carries on there. */
  function show(open: boolean, focus: boolean) {
    if (open) props.onOpen();
    else props.onHide();
    if (focus) requestAnimationFrame(() => (open ? bar?.querySelector<HTMLInputElement>("input:checked") : corner)?.focus());
  }
  // Each new refusal or error opens the bar. Hiding the bar while one still shows keeps it hidden:
  // the same refusal runs no effect again.
  createEffect(
    () => decision.refusal() ?? (error() || null),
    (urgent) => {
      if (urgent) props.onOpen();
    },
  );
  onSettled(() => {
    // d moves the focus only when it was in what d folds away, so the reading spot keeps it otherwise.
    const keys = (event: KeyboardEvent) => {
      if (event.key !== "d" || !untrack(() => props.active) || event.defaultPrevented || event.metaKey || event.ctrlKey || event.altKey || typing(event, { radio: true })) return;
      if (overlayOpen()) return;
      event.preventDefault();
      const open = !untrack(() => props.open);
      show(open, Boolean((open ? corner : bar)?.contains(document.activeElement)));
    };
    document.addEventListener("keydown", keys);
    return () => document.removeEventListener("keydown", keys);
  });
  return (
    <Show
      when={props.open}
      fallback={
        <DecideCorner
          store={store}
          counts={decision.counts()}
          button={(element) => (corner = element)}
          onOpen={() => show(true, true)}
        />
      }
    >
      <div class="decide-bar" role="group" aria-label="Your decision" ref={(element: HTMLDivElement) => (bar = element)}>
        <span class="decide-count">
          {plural(total(), "draft comment")}: {decision.counts()}
        </span>
        <label class="decide-choice">
          <input type="radio" name={name()} checked={event() === "COMMENT" && !withFixes()} disabled={busy()} onChange={() => decision.choose("COMMENT")} /> Comment
        </label>
        <label class="decide-choice">
          <input type="radio" name={name()} checked={event() === "APPROVE" && !withFixes()} disabled={busy()} onChange={() => decision.choose("APPROVE")} /> Approve
        </label>
        <Show when={decision.fixable()}>
          <label class="decide-choice">
            <input type="radio" name={name()} checked={event() === "COMMENT" && withFixes()} disabled={busy()} onChange={() => decision.choose("COMMENT", true)} />{" "}
            Comment with fixes committed
          </label>
          <label class="decide-choice">
            <input type="radio" name={name()} checked={event() === "APPROVE" && withFixes()} disabled={busy()} onChange={() => decision.choose("APPROVE", true)} />{" "}
            Approve with fixes committed
          </label>
        </Show>
        <button type="button" class="decide-edit" onClick={() => props.onEditDrafts()}>
          Edit drafts in Diff
        </button>
        <Textarea
          label="Review message"
          rows={2}
          placeholder={decision.placeholder()}
          value={decision.message()}
          onInput={(e) => decision.typeMessage(e.currentTarget.value)}
          onChange={() => decision.saveMessage()}
        />
        <MessageMarkers store={store} />
        <FixesLine store={store} />
        <span class="decide-spacer" />
        <Show when={store.state.draftsSaid}>
          {(text) => (
            <span class="w-hint" role="status">
              {text()}
            </span>
          )}
        </Show>
        <Show when={error()}>
          {(text) => (
            <span role="alert" class="w-error">
              {text()}
            </span>
          )}
        </Show>
        <SubmitRefusal store={store} decision={decision} />
        <Show when={decision.nothing()}>
          <span id={nothingId} class="w-hint">
            Add a comment or a message to submit a comment review
          </span>
        </Show>
        <Button
          variant="primary"
          disabled={busy() || store.held() || decision.nothing()}
          aria-describedby={decision.nothing() ? nothingId : undefined}
          onClick={() => decision.submit()}
        >
          {busy() ? "Submitting…" : "Submit review"}
        </Button>
        <button type="button" class="decide-edit decide-hide" aria-keyshortcuts="d" onClick={() => show(false, true)}>
          Hide <kbd aria-hidden="true">D</kbd>
        </button>
      </div>
    </Show>
  );
}

/**
 * The folded decision: a button as tall as the header's, "Decide" and the counts, which wrap to a
 * second line in a narrow column rather than end in "…". It floats over the walkthrough's corner, so it
 * sets --decide-corner-size on the walkthrough's main part to its height, which the column adds to
 * its bottom padding, so the column's end scrolls clear of it.
 */
function DecideCorner(props: { store: PageStore; counts: string; button(element: HTMLButtonElement): void; onOpen(): void }) {
  let corner: HTMLDivElement | undefined;
  onSettled(() => {
    const main = corner?.parentElement;
    if (!corner || !main) return;
    const observer = new ResizeObserver(() => main.style.setProperty("--decide-corner-size", `${corner!.offsetHeight}px`));
    observer.observe(corner);
    return () => {
      observer.disconnect();
      main.style.removeProperty("--decide-corner-size");
    };
  });
  return (
    <div class="decide-corner" ref={(element: HTMLDivElement) => (corner = element)}>
      <Show when={props.store.state.draftsSaid}>
        {(text) => (
          <span class="w-hint" role="status">
            {text()}
          </span>
        )}
      </Show>
      <Button variant="primary" class="decide-open" ref={props.button} aria-keyshortcuts="d" onClick={() => props.onOpen()}>
        <span class="decide-open-label">Decide</span> <span class="decide-open-counts">{props.counts}</span> <kbd aria-hidden="true">D</kbd>
      </Button>
    </div>
  );
}
