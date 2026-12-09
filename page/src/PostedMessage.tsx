import { createSignal, For, Show } from "solid-js";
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

/** Why a review without a message gets a comment instead, as the comment editor says it. */
export const COMMENT_NOTE = "GitHub can't add a message to a review submitted without one, so this posts as a comment on the PR.";

/** Why the message editor won't save an empty message. */
export const EMPTY_NOTE = "A message can't be emptied: GitHub can't add one back to a review left without one.";

/** What the editor writes: the review's message, starting from GitHub's (its SHA-256 for --was, a
 * note on it, and GitHub's message when it changed during the edit), or a comment on the PR. */
type Editing = { kind: "message"; was: string; note: string | null; github: string | null } | { kind: "comment"; note: string };

/**
 * The review the user submitted, as it stands on GitHub: Approved or Commented, "edited at 3:12 PM"
 * after an edit from Whooper, the message, each comment posted on the PR from here, and Edit message.
 * Edit reads the message from GitHub first and edits GitHub's copy, saying when it changed there since
 * Whooper posted it. GitHub can't add a message to a review submitted without one, so such a review
 * offers Add a comment, which posts the text as a comment on the PR, and an edit that finds GitHub's
 * message gone turns into one. ⌘↵ or Save asks Prompting Time to save it, which confirms first; Esc
 * or Cancel closes the editor. A save GitHub's message changed under keeps the user's text and shows
 * GitHub's new message, so the next save replaces it knowingly. An empty message doesn't save.
 */
export function PostedMessage(props: { store: PageStore; submitted: Submitted }) {
  const feedback = createFeedback();
  const opening = createFeedback();
  const [editing, setEditing] = createSignal<Editing | null>(null);
  const [text, setText] = createSignal("");
  const [start, setStart] = createSignal("");
  let editButton: HTMLButtonElement | undefined;
  const message = () => messageNow(props.submitted);
  const comments = () => props.submitted.added_comments ?? [];
  const edited = () => props.submitted.message_edits?.at(-1)?.at;
  const verb = () => (props.submitted.request?.event === "APPROVE" ? "Approved" : "Commented");
  const busy = () => feedback.pending() || props.store.held();
  const empty = () => !text().trim();
  const unchanged = () => text().trimEnd() === start().replace(/\r\n/g, "\n").trimEnd();
  const commenting = () => editing()?.kind === "comment";

  function comment(note: string, keep = "") {
    setText(keep);
    setStart("");
    setEditing({ kind: "comment", note });
  }

  function open() {
    if (!message().trim()) return comment(COMMENT_NOTE);
    void feedback.run("Reading the message from GitHub…", async () => {
      const now = await props.store.readPostedMessage();
      if (!now.body.trim()) {
        comment(`The review has no message on GitHub now. ${COMMENT_NOTE}`);
        return {};
      }
      setText(now.body);
      setStart(now.body);
      setEditing({ kind: "message", was: now.was, github: null, note: now.changed_on_github ? "Changed on GitHub since Whooper posted it. This is GitHub's version." : null });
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
    if (!from || empty() || busy()) return;
    if (from.kind === "comment") {
      void feedback.run("Posting on GitHub…", async () => {
        try {
          await props.store.commentOnPr(text());
        } catch (e) {
          if (e instanceof CallError && e.failure.stage === "cancelled") return {};
          throw e;
        }
        setEditing(null);
        return { text: "Posted on the PR." };
      });
      return;
    }
    if (unchanged()) return;
    void feedback.run("Saving on GitHub…", async () => {
      try {
        await props.store.editPostedMessage(text(), from.was);
      } catch (e) {
        // A cancelled confirmation leaves the editor as it was.
        if (e instanceof CallError && e.failure.stage === "cancelled") return {};
        if (!(e instanceof CallError && e.failure.exit_code === CHANGED)) throw e;
        const now = await props.store.readPostedMessage();
        if (!now.body.trim()) {
          comment(`The review's message was removed on GitHub while you edited. ${COMMENT_NOTE}`, text());
          return {};
        }
        setStart(now.body);
        setEditing({ kind: "message", was: now.was, github: now.body, note: "GitHub's message changed while you edited. Your text is kept; Save replaces GitHub's message with it." });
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
      <Show when={editing()?.kind !== "message"}>
        <Show when={message().trim()} fallback={<p class="w-hint">No message.</p>}>
          <div class="w-posted-body">
            <Markdown content={message()} />
          </div>
        </Show>
      </Show>
      <For each={comments()}>
        {(added) => (
          <div class="w-posted-comment" role="group" aria-label="Comment on the PR">
            <p class="w-hint">
              Comment on the PR · {whenText(added.at)} ·{" "}
              <a
                href={added.url}
                class="w-link"
                onClick={(event) => {
                  event.preventDefault();
                  void opening.run("Opening the comment on GitHub…", async () => (await props.store.openUrl(added.url), {}));
                }}
              >
                Open on GitHub
              </a>
            </p>
            <div class="w-posted-body">
              <Markdown content={added.body} />
            </div>
          </div>
        )}
      </For>
      <FeedbackLine feedback={opening} held={false} />
      <Show
        when={editing()}
        fallback={
          <div class="w-thread-actions">
            <Button ref={(element: HTMLButtonElement) => (editButton = element)} disabled={busy()} onClick={open}>
              {message().trim() ? "Edit message" : "Add a comment"}
            </Button>
          </div>
        }
      >
        {(from) => {
          const note = () => from().note;
          const github = () => {
            const now = from();
            return now.kind === "message" ? now.github : null;
          };
          return (
            <>
              <Show when={note()}>{(note) => <p class="w-hint" role="status">{note()}</p>}</Show>
              <Show when={github() !== null}>
                <div class="w-posted-body" aria-label="GitHub's message now">
                  <Show when={github()?.trim()} fallback={<p class="w-hint">No message.</p>}>
                    <Markdown content={github()!} />
                  </Show>
                </div>
              </Show>
              <textarea
                class="w-textarea"
                aria-label={commenting() ? "Comment on the PR" : "Review message on GitHub"}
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
              <Show when={!commenting() && empty()}>
                <p class="w-hint">{EMPTY_NOTE}</p>
              </Show>
              <div class="w-thread-actions">
                <Button variant="primary" disabled={busy() || empty() || (!commenting() && unchanged())} onClick={save}>
                  {commenting() ? (feedback.pending() ? "Posting…" : "Post comment") : feedback.pending() ? "Saving…" : "Save"}
                </Button>
                <Button disabled={feedback.pending()} onClick={close}>
                  Cancel
                </Button>
                <span class="w-hint">{commenting() ? "⌘↵ posts" : "⌘↵ saves"} · Esc cancels</span>
              </div>
            </>
          );
        }}
      </Show>
      <FeedbackLine feedback={feedback} held />
    </section>
  );
}
