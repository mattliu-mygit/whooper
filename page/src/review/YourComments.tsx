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
  no_ask: "No ask",
  unchecked: "Not checked",
};

/** The ID follow-up.json and the overview give the review's message, apart from its comments c1, c2, ... */
const MESSAGE = "m";

/** One comment the user posted, or the review's message (id m), with what the follow-up says became of it. */
export type YourComment = {
  id: string;
  /** "Review message" for m; null for a comment. */
  label: string | null;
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
 * What a follow-up checks: the review's message first, when follow-up.json lists it as m, then the
 * comments in the order the user posted them, each with what the overview's follow_up says became of
 * it; one it says nothing of is not checked. Empty for a review that is no follow-up.
 */
export function yourComments(followUp: FollowUp | null | undefined, overview: Overview | null | undefined): YourComment[] {
  if (!followUp) return [];
  const said = new Map((overview?.follow_up?.comments ?? []).map((comment) => [comment.id, comment]));
  const firstLine = (body: string) => body.split("\n").find((line) => line.trim() && line.trim() !== "AI comment (vetted)")?.trim();
  const posted = [
    ...(followUp.review_message ? [{ ...followUp.review_message, id: MESSAGE, path: "" }] : []),
    ...followUp.comments,
  ];
  return posted.map((item) => {
    const entry = said.get(item.id);
    const where = entry?.path ? `${entry.path}${entry.line ? `:${entry.line}` : ""}` : null;
    return {
      id: item.id,
      label: item.id === MESSAGE ? "Review message" : null,
      status: entry?.status ?? "unchecked",
      summary: entry?.summary ?? firstLine(item.body) ?? item.path,
      evidence: entry?.evidence ?? null,
      problem: entry?.problem ?? null,
      at: where,
      url: item.url,
    };
  });
}

/** "2 of 4 addressed · 1 doesn't hold · review message still open": the comments and review message
 * fixed or answered in a way that holds, of all there are to address (a message that asks nothing is
 * none), those whose fix or answer doesn't hold, and whether the review message is still open. */
export const addressedText = (comments: YourComment[]) => {
  const done = comments.filter((comment) => comment.status === "fixed" || comment.status === "answered").length;
  const wrong = comments.filter((comment) => doesntHold(comment.status)).length;
  const total = comments.filter((comment) => comment.status !== "no_ask").length;
  const messageOpen = comments.some((comment) => comment.id === MESSAGE && comment.status === "open");
  return `${done} of ${total} addressed${wrong > 0 ? ` · ${wrong} ${wrong === 1 ? "doesn't hold" : "don't hold"}` : ""}${messageOpen ? " · review message still open" : ""}`;
};

/** Your comments' body: the follow-up's summary, then the review message, when it checks one, and each
 * comment, with its status word, what it asked, the evidence, what is still wrong when its fix or
 * answer doesn't hold, a link to its thread (or the review) on GitHub, and the reply the follow-up
 * drafted (ThreadReplyDraft). */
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
                <strong class="walk-comment-status">{STATUS[comment.status]}</strong>{" "}
                <Show when={comment.label}>{(label) => <span class="walk-comment-label">{label()}: </span>}</Show>
                <Inline text={comment.summary} />
                <Show when={comment.url}>
                  {(url) => (
                    <>
                      {" · "}
                      <a
                        class="w-link"
                        href={url()}
                        title={comment.label ? "Open your review on GitHub" : "Open the comment's thread on GitHub"}
                        onClick={(event) => {
                          event.preventDefault();
                          void props.store.openUrl(url()).catch(() => undefined);
                        }}
                      >
                        {comment.label ? "Review" : "Thread"}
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
 * whooper-submit posts as a reply in that thread, or to the review message, which it posts as a
 * comment in the PR's conversation that quotes the message: it starts included, and its buttons are Leave out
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
    <section
      class="w-thread walk-thread-reply"
      aria-label={props.reply.comment === MESSAGE ? "Draft reply to your review message" : `Draft reply to your comment ${props.reply.comment}`}
      data-included={included() ? "yes" : "no"}
    >
      <div class="w-thread-head">
        <p class="w-thread-meta">
          {props.reply.comment === MESSAGE ? "Draft comment on the PR, quoting your message" : "Draft reply in this thread"} · {included() ? "included" : "left out"}
        </p>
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
