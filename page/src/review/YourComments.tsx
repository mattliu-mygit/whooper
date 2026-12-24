import { createSignal, For, Show } from "solid-js";
import { Button, Markdown, createFeedback, FeedbackLine } from "solid-ditto";
import type { FollowUp, FollowUpItem, FollowUpStatus, Overview, ThreadReply } from "../protocol";
import { isMessage, itemName, threadReplies, type PageStore } from "../store";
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
  doesnt_hold: "Comment was wrong",
  unchecked: "Not checked",
};

/** The words for a follow-up of local work, whose items are an earlier review's findings rather than
 * comments the user posted: a finding that was wrong itself says so. */
const FINDING_STATUS: Record<FollowUpStatus | "unchecked", string> = { ...STATUS, doesnt_hold: "Finding was wrong" };

/** What the walkthrough calls the section: a PR's follow-up checks the comments the user posted, and
 * a follow-up of local work (whooper review-local-work --follow-up) the earlier review's findings. */
export const yourCommentsTitle = (followUp: FollowUp | null | undefined) => (followUp?.local ? "Earlier findings" : "Your comments");

/** One comment the user posted, or a review message, with what the follow-up says became of it. */
export type YourComment = {
  id: string;
  /** "Review message" for a message; null for a comment. */
  label: string | null;
  /** The review it came from, oldest first from 1; null in a follow-up from before rounds. */
  round: number | null;
  status: FollowUpStatus | "unchecked";
  /** An earlier follow-up settled it and this one did not check it again: status, summary, and
   * evidence are that follow-up's, and checked says when it ran. */
  settled: boolean;
  checked: string | null;
  summary: string;
  evidence: string | null;
  /** What is still wrong, for a fix or answer that doesn't hold. */
  problem: string | null;
  at: string | null;
  url: string | null;
  /** GitHub shows its thread resolved. */
  resolved: boolean;
};

/** Whether the author fixed or answered a comment in a way that doesn't hold. */
const doesntHold = (status: YourComment["status"]) => status === "fixed_incorrectly" || status === "answer_wrong";

/** Whether a comment still waits on the author: open, or one the follow-up said nothing of. */
const stillOpen = (status: YourComment["status"]) => status === "open" || status === "unchecked";

/** The date in a run ID such as 20311208T192453Z-12, as "2031-12-08". */
const runDate = (runId: string) => {
  const match = /^(\d{4})(\d{2})(\d{2})T/.exec(runId);
  return match ? `${match[1]}-${match[2]}-${match[3]}` : runId;
};

/** follow-up.json's items: since rounds, its items; from before, its review message as m and its comments. */
function followUpItems(followUp: FollowUp): FollowUpItem[] {
  if (followUp.items) return followUp.items;
  return [
    ...(followUp.review_message ? [{ ...followUp.review_message, round: 0, kind: "message" as const, github_id: null }] : []),
    ...(followUp.comments ?? []).map((c) => ({ ...c, round: 0, kind: "comment" as const, github_id: null })),
  ];
}

/**
 * What a follow-up checks, every round's review messages and comments, each with what the overview's
 * follow_up says became of it; an item it says nothing of is settled when an earlier follow-up settled
 * it, with that one's status, else not checked. The order is the one Your comments shows: items still
 * waiting on the author (doesn't hold, open, not checked), then those this follow-up found addressed,
 * then the settled ones; in each, the newest round first, and in a round the message, then the
 * comments as posted. Empty for a review that is no follow-up.
 */
export function yourComments(followUp: FollowUp | null | undefined, overview: Overview | null | undefined): YourComment[] {
  if (!followUp) return [];
  const said = new Map((overview?.follow_up?.comments ?? []).map((comment) => [comment.id, comment]));
  const firstLine = (body: string) => body.split("\n").find((line) => line.trim() && line.trim() !== "AI comment (vetted)")?.trim();
  const comments = followUpItems(followUp).map((item): YourComment => {
    const entry = said.get(item.id);
    const settled = !entry && item.settled === true && !!item.earlier;
    const judged = entry ?? (settled ? item.earlier : undefined);
    const where = judged?.path ? `${judged.path}${judged.line ? `:${judged.line}` : ""}` : null;
    return {
      id: item.id,
      label: isMessage(item.id) ? "Review message" : null,
      round: item.round || null,
      status: judged?.status ?? "unchecked",
      settled,
      checked: settled && item.earlier ? runDate(item.earlier.run_id) : null,
      summary: judged?.summary ?? item.title ?? firstLine(item.body) ?? item.path ?? "",
      evidence: judged?.evidence ?? null,
      problem: judged?.problem ?? null,
      at: where,
      url: item.url,
      resolved: item.resolved === true,
    };
  });
  const group = (c: YourComment) => (c.settled ? 2 : stillOpen(c.status) || doesntHold(c.status) ? 0 : 1);
  return comments
    .map((comment, index) => ({ comment, index }))
    .sort((a, b) => group(a.comment) - group(b.comment) || (b.comment.round ?? 0) - (a.comment.round ?? 0) || a.index - b.index)
    .map(({ comment }) => comment);
}

/** "5 of 8 addressed · 1 doesn't hold · 2 from round 1 still open · 1 resolved on GitHub but not fixed
 * · review message still open", as whooper-status words it: the items fixed or answered in a way that
 * holds, settled ones by the status that settled them, of all there are to address (a message that asks
 * nothing, or a comment that was wrong itself, is none), those whose fix or answer doesn't hold, how many of each earlier round still wait
 * on the author, how many GitHub shows resolved without a fix that holds, and whether the newest
 * round's message is still open. */
export const addressedText = (comments: YourComment[]) => {
  const done = comments.filter((comment) => comment.status === "fixed" || comment.status === "answered").length;
  const wrong = comments.filter((comment) => doesntHold(comment.status)).length;
  const total = comments.filter((comment) => comment.status !== "no_ask" && comment.status !== "doesnt_hold").length;
  const newest = Math.max(0, ...comments.map((comment) => comment.round ?? 0));
  const earlier = new Map<number, number>();
  for (const comment of comments) {
    if (comment.round && comment.round < newest && stillOpen(comment.status)) earlier.set(comment.round, (earlier.get(comment.round) ?? 0) + 1);
  }
  const rounds = [...earlier].sort(([a], [b]) => a - b).map(([round, count]) => `${count} from round ${round}`);
  const resolved = comments.filter((comment) => comment.resolved && (stillOpen(comment.status) || doesntHold(comment.status))).length;
  const messageOpen = comments.some((comment) => comment.label && (comment.round ?? 0) === newest && comment.status === "open");
  return [
    `${done} of ${total} addressed`,
    ...(wrong > 0 ? [`${wrong} ${wrong === 1 ? "doesn't hold" : "don't hold"}`] : []),
    ...(rounds.length > 0 ? [`${rounds.join(" and ")} still open`] : []),
    ...(resolved > 0 ? [`${resolved} resolved on GitHub but not fixed`] : []),
    ...(messageOpen ? ["review message still open"] : []),
  ].join(" · ");
};

/** Your comments' body: the follow-up's summary, then each item it checked, those still waiting on the
 * author first, and the settled ones folded under "Settled earlier · N". */
export function YourComments(props: { store: PageStore; comments: YourComment[]; summary: string | null; local?: boolean }) {
  const replyTo = (id: string) => {
    const review = props.store.state.review;
    return review ? threadReplies(review).find((reply) => reply.comment === id) : undefined;
  };
  // Rounds are worth naming only when there are several.
  const rounds = () => new Set(props.comments.map((comment) => comment.round)).size > 1;
  const checked = () => props.comments.filter((comment) => !comment.settled);
  const settled = () => props.comments.filter((comment) => comment.settled);
  const item = (comment: YourComment) => (
    <CommentItem store={props.store} comment={comment} rounds={rounds()} reply={replyTo(comment.id)} words={props.local ? FINDING_STATUS : STATUS} />
  );
  return (
    <>
      <Show when={props.summary}>{(summary) => <p><Inline text={summary()} /></p>}</Show>
      <ul class="walk-your-comments">
        <For each={checked()}>{item}</For>
      </ul>
      <Show when={settled().length > 0}>
        <details class="walk-settled">
          <summary>Settled earlier · {settled().length}</summary>
          <ul class="walk-your-comments">
            <For each={settled()}>{item}</For>
          </ul>
        </details>
      </Show>
    </>
  );
}

/** One item of Your comments: its status word, its round when there are several, a flag when GitHub
 * shows its thread resolved but it is not fixed, what it asked, a link to its thread (or its review)
 * on GitHub, the evidence (for a settled item, with when it was checked), what is still wrong when its
 * fix or answer doesn't hold, and the reply the follow-up drafted (ThreadReplyDraft). */
function CommentItem(props: { store: PageStore; comment: YourComment; rounds: boolean; reply: ThreadReply | undefined; words: Record<YourComment["status"], string> }) {
  const comment = () => props.comment;
  const unfixed = () => comment().resolved && (stillOpen(comment().status) || doesntHold(comment().status));
  return (
    <li data-status={comment().status}>
      <p>
        <strong class="walk-comment-status">{props.words[comment().status]}</strong>{" "}
        <Show when={props.rounds && comment().round}>{(round) => <span class="walk-comment-label">Round {round()} · </span>}</Show>
        <Show when={unfixed()}>
          <span class="walk-comment-label">Resolved on GitHub, but not fixed · </span>
        </Show>
        <Show when={comment().label}>{(label) => <span class="walk-comment-label">{label()}: </span>}</Show>
        <Inline text={comment().summary} />
        <Show when={comment().url}>
          {(url) => (
            <>
              {" · "}
              <a
                class="w-link"
                href={url()}
                title={comment().label ? "Open your review on GitHub" : "Open the comment's thread on GitHub"}
                onClick={(event) => {
                  event.preventDefault();
                  void props.store.openUrl(url()).catch(() => undefined);
                }}
              >
                {comment().label ? "Review" : "Thread"}
              </a>
            </>
          )}
        </Show>
      </p>
      <Show when={comment().evidence}>
        {(evidence) => (
          <p class="walk-comment-evidence">
            <Show when={comment().checked}>{(checked) => <>Checked {checked()}{" · "}</>}</Show>
            <Show when={comment().at}>{(at) => <><code>{at()}</code>{" · "}</>}</Show>
            <Inline text={evidence()} />
          </p>
        )}
      </Show>
      <Show when={doesntHold(comment().status) && comment().problem}>
        {(problem) => (
          <p class="walk-comment-problem">
            <strong>What's still wrong:</strong> <Inline text={problem() as string} />
          </p>
        )}
      </Show>
      <Show when={props.reply}>{(reply) => <ThreadReplyDraft store={props.store} reply={reply()} />}</Show>
    </li>
  );
}

/**
 * The reply the follow-up drafted in the thread of a comment whose fix or answer doesn't hold, which
 * whooper-submit posts as a reply in that thread, or to a review message, which it posts as a
 * comment in the PR's conversation that quotes the message, or the retraction of a comment that was
 * wrong itself, which whooper-submit posts in its thread before it resolves the thread: it starts included, and its buttons are Leave out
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
      aria-label={`Draft reply to ${itemName(props.reply.comment)}`}
      data-included={included() ? "yes" : "no"}
    >
      <div class="w-thread-head">
        <p class="w-thread-meta">
          {isMessage(props.reply.comment) ? "Draft comment on the PR, quoting your message" : props.reply.kind === "retraction" ? "Draft retraction in this thread, which resolves it" : "Draft reply in this thread"} · {included() ? "included" : "left out"}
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
      <FeedbackLine line={feedback.line()} held />
    </section>
  );
}
