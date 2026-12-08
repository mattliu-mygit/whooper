import { createSignal, Show } from "solid-js";
import { Button, Markdown } from "@prompting-time/ui";
import { createFeedback, FeedbackLine } from "./feedback";
import { CallError, type Submitted } from "./protocol";
import type { PageStore } from "./store";
import { whenText } from "./text";

/** whooper review-message edit's exit when GitHub's message changed since the page read it. */
const CHANGED = 13;

/** The posted review's message as Whooper last set it: the newest edit's, else the one submit posted. */
export const messageNow = (submitted: Submitted) => submitted.message_edits?.at(-1)?.new ?? submitted.request?.body ?? "";

/** Whether the posted review has a message the user can edit: whooper-submit posted a review, not only
 * thread replies. */
export const editable = (submitted: Submitted | null | undefined): submitted is Submitted =>
  submitted?.status === "posted" && submitted.response?.id != null;

/** The open review's submit.json when it posted a review whose message the user can edit, else null. */
export const postedReview = (store: PageStore): Submitted | null => {
  const submitted = store.state.shown?.submitted;
  return editable(submitted) ? submitted : null;
};

/** The editor's start: GitHub's message, its SHA-256 for --was, and what the editor says of it. */
type Editing = { was: string; note: string | null; github: string | null };

/**
 * The review the user submitted, as it stands on GitHub: Approved or Commented, "edited at 3:12 PM"
 * after an edit from Whooper, the message, and Edit message (Add a message for a review posted
 * without one). Edit reads the message from GitHub first and edits GitHub's copy, saying when it
 * changed there since Whooper posted it. ⌘↵ or Save asks Prompting Time to save it, which confirms
 * first; Esc or Cancel closes the editor. A save GitHub's message changed under keeps the user's text
 * and shows GitHub's new message, so the next save replaces it knowingly.
 */
export function PostedMessage(props: { store: PageStore; submitted: Submitted }) {
  const feedback = createFeedback();
  const [editing, setEditing] = createSignal<Editing | null>(null);
  const [text, setText] = createSignal("");
  const [start, setStart] = createSignal("");
  let editButton: HTMLButtonElement | undefined;
  const message = () => messageNow(props.submitted);
  const edited = () => props.submitted.message_edits?.at(-1)?.at;
  const verb = () => (props.submitted.request?.event === "APPROVE" ? "Approved" : "Commented");
  const busy = () => feedback.pending() || props.store.held();
  const unchanged = () => text().trimEnd() === start().replace(/\r\n/g, "\n").trimEnd();

  function open() {
    void feedback.run("Reading the message from GitHub…", async () => {
      const now = await props.store.readPostedMessage();
      setText(now.body);
      setStart(now.body);
      setEditing({ was: now.was, github: null, note: now.changed_on_github ? "Changed on GitHub since Whooper posted it. This is GitHub's version." : null });
      return {};
    });
  }

  function close() {
    setEditing(null);
    feedback.clear();
    requestAnimationFrame(() => editButton?.focus());
  }

  function save() {
    const from = editing();
    if (!from || unchanged() || busy()) return;
    void feedback.run("Saving on GitHub…", async () => {
      try {
        await props.store.editPostedMessage(text(), from.was);
      } catch (e) {
        // A cancelled confirmation leaves the editor as it was.
        if (e instanceof CallError && e.failure.stage === "cancelled") return {};
        if (!(e instanceof CallError && e.failure.exit_code === CHANGED)) throw e;
        const now = await props.store.readPostedMessage();
        setStart(now.body);
        setEditing({ was: now.was, github: now.body, note: "GitHub's message changed while you edited. Your text is kept; Save replaces GitHub's message with it." });
        return {};
      }
      setEditing(null);
      return { text: "Saved on GitHub." };
    });
  }

  return (
    <section class="w-posted" aria-label="Your review on GitHub">
      <p class="w-posted-head">
        <strong>Your review on GitHub</strong> · {verb()}
        <Show when={edited()}>{(at) => <span class="w-hint"> · edited {whenText(at())}</span>}</Show>
      </p>
      <Show
        when={editing()}
        fallback={
          <>
            <Show when={message().trim()} fallback={<p class="w-hint">No message.</p>}>
              <div class="w-posted-body">
                <Markdown content={message()} />
              </div>
            </Show>
            <div class="w-thread-actions">
              <Button ref={(element: HTMLButtonElement) => (editButton = element)} disabled={busy()} onClick={open}>
                {message().trim() ? "Edit message" : "Add a message"}
              </Button>
            </div>
          </>
        }
      >
        {(from) => (
          <>
            <Show when={from().note}>{(note) => <p class="w-hint" role="status">{note()}</p>}</Show>
            <Show when={from().github}>
              {(github) => (
                <div class="w-posted-body" aria-label="GitHub's message now">
                  <Show when={github().trim()} fallback={<p class="w-hint">No message.</p>}>
                    <Markdown content={github()} />
                  </Show>
                </div>
              )}
            </Show>
            <textarea
              class="w-textarea"
              aria-label="Review message on GitHub"
              rows={Math.min(12, Math.max(3, text().split("\n").length + 1))}
              value={text()}
              ref={(element: HTMLTextAreaElement) => requestAnimationFrame(() => element.focus())}
              onInput={(e) => setText(e.currentTarget.value)}
              onKeyDown={(event) => {
                if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) {
                  event.preventDefault();
                  save();
                } else if (event.key === "Escape" && !feedback.pending()) {
                  // Ahead of the walkthrough's Esc, which would close the open place.
                  event.preventDefault();
                  event.stopPropagation();
                  close();
                }
              }}
            />
            <div class="w-thread-actions">
              <Button variant="primary" disabled={busy() || unchanged()} onClick={save}>
                {feedback.pending() ? "Saving…" : "Save"}
              </Button>
              <Button disabled={feedback.pending()} onClick={close}>
                Cancel
              </Button>
              <span class="w-hint">⌘↵ saves · Esc cancels</span>
            </div>
          </>
        )}
      </Show>
      <FeedbackLine feedback={feedback} held />
    </section>
  );
}
