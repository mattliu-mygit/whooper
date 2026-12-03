import { createSignal, For, Show } from "solid-js";
import { Button, Markdown } from "@prompting-time/ui";
import { createFeedback, FeedbackLine } from "../feedback";
import type { FollowUp, FollowUpStatus, Overview, ThreadReply } from "../protocol";
import { threadReplies, type PageStore } from "../store";
import { Inline } from "../text";

/** How Your comments names what became of a comment, and of one the follow-up said nothing of. Each
 * word has its color too (review.css), so the word alone says it. */
const STATUS: Record<FollowUpStatus | "unchecked", string> = {
  fixed: "Fixed",
  fixed_incorrectly: "Fix doesn't hold",
  answered: "Answered",
  answer_wrong: "Answer doesn't hold",
  open: "Still open",
  unchecked: "Not checked",
};

/** One comment the user posted, with what the follow-up says became of it. */
export type YourComment = {
  id: string;
  status: FollowUpStatus | "unchecked";
  summary: string;
  evidence: string | null;
  /** What is still wrong, for a fix or answer that doesn't hold. */
  problem: string | null;
  at: string | null;
  url: string | null;
};

/** Whether the author fixed or answered a comment in a way that doesn't hold. */
const doesntHold = (status: YourComment["status"]) => status === "fixed_incorrectly" || status === "answer_wrong";

/**
 * The comments a follow-up checks, in the order the user posted them, each with what the overview's
 * follow_up says became of it; one it says nothing of is not checked. Empty for a review that is no
 * follow-up.
 */
export function yourComments(followUp: FollowUp | null | undefined, overview: Overview | null | undefined): YourComment[] {
  if (!followUp) return [];
  const said = new Map((overview?.follow_up?.comments ?? []).map((comment) => [comment.id, comment]));
  return followUp.comments.map((posted) => {
    const entry = said.get(posted.id);
    const where = entry?.path ? `${entry.path}${entry.line ? `:${entry.line}` : ""}` : null;
    return {
      id: posted.id,
      status: entry?.status ?? "unchecked",
      summary: entry?.summary ?? posted.body.split("\n").find((line) => line.trim() && line.trim() !== "AI comment (vetted)")?.trim() ?? posted.path,
      evidence: entry?.evidence ?? null,
      problem: entry?.problem ?? null,
      at: where,
      url: posted.url,
    };
  });
}

/** "2 of 4 addressed · 1 doesn't hold": the comments fixed or answered in a way that holds, of all the
 * user posted, and those whose fix or answer doesn't hold. */
export const addressedText = (comments: YourComment[]) => {
  const done = comments.filter((comment) => comment.status === "fixed" || comment.status === "answered").length;
  const wrong = comments.filter((comment) => doesntHold(comment.status)).length;
  return `${done} of ${comments.length} addressed${wrong > 0 ? ` · ${wrong} ${wrong === 1 ? "doesn't hold" : "don't hold"}` : ""}`;
};

/** Your comments' body: the follow-up's summary, then each comment with its status word, what it
 * asked, the evidence, what is still wrong when its fix or answer doesn't hold, a link to its thread on
 * GitHub, and the reply the follow-up drafted in that thread (ThreadReplyDraft). */
export function YourComments(props: { store: PageStore; comments: YourComment[]; summary: string | null }) {
  const replyTo = (id: string) => {
    const review = props.store.state.review;
    return review ? threadReplies(review).find((reply) => reply.comment === id) : undefined;
  };
  return (
    <>
      <Show when={props.summary}>{(summary) => <p><Inline text={summary()} /></p>}</Show>
      <ul class="walk-your-comments">
        <For each={props.comments}>
          {(comment) => (
            <li data-status={comment.status}>
              <p>
                <strong class="walk-comment-status">{STATUS[comment.status]}</strong> <Inline text={comment.summary} />
                <Show when={comment.url}>
                  {(url) => (
                    <>
                      {" · "}
                      <a
                        class="w-link"
                        href={url()}
                        title="Open the comment's thread on GitHub"
                        onClick={(event) => {
                          event.preventDefault();
                          void props.store.openUrl(url()).catch(() => undefined);
                        }}
                      >
                        Thread
                      </a>
                    </>
                  )}
                </Show>
              </p>
              <Show when={comment.evidence}>
                {(evidence) => (
                  <p class="walk-comment-evidence">
                    <Show when={comment.at}>{(at) => <><code>{at()}</code>{" · "}</>}</Show>
                    <Inline text={evidence()} />
                  </p>
                )}
              </Show>
              <Show when={doesntHold(comment.status) && comment.problem}>
                {(problem) => (
                  <p class="walk-comment-problem">
                    <strong>What's still wrong:</strong> <Inline text={problem() as string} />
                  </p>
                )}
              </Show>
              <Show when={replyTo(comment.id)}>{(reply) => <ThreadReplyDraft store={props.store} reply={reply()} />}</Show>
            </li>
          )}
        </For>
      </ul>
    </>
  );
}

/**
 * The reply the follow-up drafted in the thread of a comment whose fix or answer doesn't hold, which
 * whooper-submit posts as a reply in that thread: it starts included, and its buttons are Leave out
 * (Include once left out), Edit, whose editor saves on ⌘↵ and cancels on Esc, and Discard, which takes
 * it out of the drafts (whooper draft remove). Each change goes to the host as a whooper-draft request,
 * and the card's line says what it did or why it failed. While the review takes no more changes, the
 * buttons are disabled.
 */
function ThreadReplyDraft(props: { store: PageStore; reply: ThreadReply }) {
  const store = props.store;
  const feedback = createFeedback();
  const choice = () => store.state.review?.drafts.findings[props.reply.id];
  const included = () => choice()?.included ?? false;
  const text = () => choice()?.text ?? props.reply.body;
  const [editing, setEditing] = createSignal(false);
  const [edited, setEdited] = createSignal("");
  const off = () => feedback.pending() || store.locked();

  async function include(next: boolean) {
    if (feedback.busy()) return;
    await feedback.run(next ? "Including…" : "Leaving out…", async () => {
      await store.changeDraft({ op: next ? "include" : "leave-out", finding: props.reply.id });
      return { text: next ? "Included." : "Left out." };
    });
  }

  async function save() {
    if (feedback.busy()) return;
    let saved = false;
    await feedback.run("Saving…", async () => {
      await store.changeDraft({ op: "text", finding: props.reply.id, text: edited() });
      saved = true;
      return { text: "Saved." };
    });
    if (saved) setEditing(false);
  }

  async function discard() {
    if (feedback.busy()) return;
    await feedback.run("Discarding…", async () => ({ text: await store.discard(props.reply.id) }));
  }

  return (
    <section class="w-thread walk-thread-reply" aria-label={`Draft reply to your comment ${props.reply.comment}`} data-included={included() ? "yes" : "no"}>
      <div class="w-thread-head">
        <p class="w-thread-meta">Draft reply in this thread · {included() ? "included" : "left out"}</p>
        <Show when={!editing()}>
          <div class="w-thread-buttons">
            <Button disabled={off()} onClick={() => include(!included())}>
              {included() ? "Leave out" : "Include"}
            </Button>
            <Button
              disabled={off()}
              onClick={() => {
                setEdited(text());
                setEditing(true);
                feedback.clear();
              }}
            >
              Edit
            </Button>
            <Button disabled={off()} onClick={discard}>
              Discard
            </Button>
          </div>
        </Show>
      </div>
      <Show
        when={editing()}
        fallback={
          <div class="w-thread-body">
            <Markdown content={text()} />
          </div>
        }
      >
        <textarea
          class="w-textarea"
          aria-label="Reply"
          rows={Math.min(12, Math.max(4, edited().split("\n").length + 1))}
          value={edited()}
          onInput={(e) => setEdited(e.currentTarget.value)}
          onKeyDown={(event) => {
            if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) {
              event.preventDefault();
              void save();
            } else if (event.key === "Escape" && !feedback.pending()) {
              event.preventDefault();
              event.stopPropagation();
              setEditing(false);
            }
          }}
        />
        <div class="w-thread-actions">
          <Button variant="primary" disabled={feedback.pending()} onClick={save}>
            {feedback.pending() ? "Saving…" : "Save"}
          </Button>
          <Button disabled={feedback.pending()} onClick={() => setEditing(false)}>
            Cancel
          </Button>
          <span class="w-hint">⌘↵ saves · Esc cancels</span>
        </div>
      </Show>
      <FeedbackLine feedback={feedback} held />
    </section>
  );
}
