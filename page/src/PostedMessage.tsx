import { createSignal, For, Show } from "solid-js";
import { Button, Markdown, createFeedback, FeedbackLine } from "solid-ditto";
import { CallError } from "solid-ditto/plugin-page";
import type { Decision, DecisionChange, Submitted } from "./protocol";
import type { PageStore } from "./store";
import { shortSha, whenText } from "./text";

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

/** The posted review's decision now: the newest change made from Whooper's, else the event submit
 * posted, as whooper's review_decision::decision reads it. */
export const decisionNow = (submitted: Submitted): Decision => submitted.decision_changes?.at(-1)?.to ?? submitted.request?.event ?? "COMMENT";

/** The head line's word for each decision. */
const DECISION_WORDS: Record<Decision, string> = {
  APPROVE: "Approved",
  COMMENT: "Commented",
  REQUEST_CHANGES: "Changes requested",
  DISMISSED: "Approval withdrawn",
};

/** Why withdrawing can end in a review that requests changes, as the withdraw form says it. */
export const WITHDRAW_NOTE =
  "GitHub requires a message. Whooper dismisses your approval; if GitHub refuses, as it does on a protected branch for anyone who may not dismiss reviews, Whooper requests changes with this message instead, which replaces the approval.";

/** One change of the decision as the history lists it: "Approved at 3:12 PM on 1a2b3c4d5e6f", or how
 * an approval was withdrawn. */
function changeWords(change: DecisionChange): string {
  const when = whenText(change.at);
  if (change.method === "approve") return `Approved ${when}${change.commit_id ? ` on ${shortSha(change.commit_id)}` : ""}`;
  if (change.method === "dismiss") return `Withdrew the approval ${when}: dismissed it on GitHub`;
  return `Withdrew the approval ${when}: GitHub refused to dismiss it${change.dismiss_refused ? ` (${change.dismiss_refused})` : ""}, so Whooper requested changes, which replaces it`;
}

/** What the decision form changes: approve at head, the PR's head the page read, saying whether it is
 * the commit the review was on (reviewed) and why the form opened again (note); or withdraw. */
type Deciding = { kind: "approve"; head: string; reviewed: string; note: string | null } | { kind: "withdraw" };

/** whooper review-decision's exit when the PR's head moved since the page read it. */
const HEAD_MOVED = 13;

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
 *
 * GitHub can't change a submitted review's decision, so the section changes it with a new review:
 * Approve, on a review that does not approve, reads the PR's head from GitHub and says which commit it
 * approves, warning when that is not the one the review was on, then approves it with an optional
 * message; Withdraw approval, on one that approves, asks for the message GitHub requires and dismisses
 * the approval, or requests changes when GitHub refuses that. Both save after Prompting Time's
 * confirmation, and the head line and the history list show the decision as it stands.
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
  const decision = () => decisionNow(props.submitted);
  const verb = () => DECISION_WORDS[decision()] ?? "Commented";
  const changes = () => props.submitted.decision_changes ?? [];
  // GitHub refuses to edit a dismissed review's message.
  const dismissed = () => changes().some((c) => c.method === "dismiss" && c.review_id === props.submitted.response?.id);
  const deciding = createFeedback();
  const [form, setForm] = createSignal<Deciding | null>(null);
  const [reason, setReason] = createSignal("");
  let decideButton: HTMLButtonElement | undefined;
  const busy = () => feedback.pending() || deciding.pending() || props.store.held();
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

  function closeForm() {
    setForm(null);
    deciding.clear();
    requestAnimationFrame(() => decideButton?.focus());
  }

  function openDecision() {
    setReason("");
    if (decision() === "APPROVE") {
      setForm({ kind: "withdraw" });
      return;
    }
    void deciding.run("Reading the PR's head from GitHub…", async () => {
      const now = await props.store.readDecision();
      setForm({ kind: "approve", head: now.pr_head, reviewed: now.reviewed_commit, note: null });
      return {};
    });
  }

  function decide() {
    const now = form();
    if (!now || busy()) return;
    if (now.kind === "withdraw") {
      if (!reason().trim()) return;
      void deciding.run("Withdrawing the approval on GitHub…", async () => {
        let printed: string;
        try {
          printed = await props.store.withdrawApproval(reason());
        } catch (e) {
          if (e instanceof CallError && e.failure.stage === "cancelled") return {};
          throw e;
        }
        setForm(null);
        // Whooper's line says which way it withdrew the approval; its link shows in the history.
        return { text: printed.replace(/: https:\/\/\S+$/, ".") };
      });
      return;
    }
    void deciding.run("Approving on GitHub…", async () => {
      try {
        await props.store.approveReview(now.head, reason());
      } catch (e) {
        if (e instanceof CallError && e.failure.stage === "cancelled") return {};
        if (!(e instanceof CallError && e.failure.exit_code === HEAD_MOVED)) throw e;
        const read = await props.store.readDecision();
        setForm({ kind: "approve", head: read.pr_head, reviewed: read.reviewed_commit, note: `The PR's head moved while you looked, from ${shortSha(now.head)} to ${shortSha(read.pr_head)}. Nothing was approved.` });
        return {};
      }
      setForm(null);
      return { text: `Approved on GitHub at ${shortSha(now.head)}.` };
    });
  }

  const formKeys = (event: KeyboardEvent) => {
    if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) {
      event.preventDefault();
      decide();
    } else if (event.key === "Escape" && !deciding.pending()) {
      event.preventDefault();
      event.stopPropagation();
      closeForm();
    }
  };

  return (
    <section class="w-posted" aria-label="Your review on GitHub">
      <p class="w-posted-head">
        <strong>Your review on GitHub</strong> · {verb()}
        <Show when={edited()}>{(at) => <span class="w-hint"> · edited {whenText(at())}</span>}</Show>
      </p>
      <Show when={changes().length > 0}>
        <ol class="w-posted-decisions" aria-label="Decision history">
          <li class="w-hint">
            {props.submitted.request?.event === "APPROVE" ? "Approved" : "Commented"}
            {props.submitted.response?.submitted_at ? ` ${whenText(props.submitted.response.submitted_at)}` : ""}
            {props.submitted.request?.commit_id ? ` on ${shortSha(props.submitted.request.commit_id)}` : ""}
          </li>
          <For each={changes()}>
            {(change) => (
              <li>
                <span class="w-hint">
                  {changeWords(change)} ·{" "}
                  <a
                    href={change.url}
                    class="w-link"
                    onClick={(event) => {
                      event.preventDefault();
                      void opening.run("Opening the review on GitHub…", async () => (await props.store.openUrl(change.url), {}));
                    }}
                  >
                    Open on GitHub
                  </a>
                </span>
                <Show when={change.message.trim()}>
                  <div class="w-posted-body">
                    <Markdown content={change.message} />
                  </div>
                </Show>
              </li>
            )}
          </For>
        </ol>
      </Show>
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
      <FeedbackLine line={opening.line()} held={false} />
      <Show
        when={editing()}
        fallback={
          <Show when={!form()}>
            <div class="w-thread-actions">
              <Show when={!dismissed()}>
                <Button ref={(element: HTMLButtonElement) => (editButton = element)} disabled={busy()} onClick={open}>
                  {message().trim() ? "Edit message" : "Add a comment"}
                </Button>
              </Show>
              {/* GitHub refuses an approval of the user's own PR. */}
              <Show when={decision() === "APPROVE" || !props.store.state.shown?.own_pr}>
                <Button ref={(element: HTMLButtonElement) => (decideButton = element)} disabled={busy()} onClick={openDecision}>
                  {decision() === "APPROVE" ? "Withdraw approval" : "Approve"}
                </Button>
              </Show>
            </div>
          </Show>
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
      <FeedbackLine line={feedback.line()} held />
      <Show when={form()}>
        {(now) => {
          const approving = () => {
            const f = now();
            return f.kind === "approve" ? f : null;
          };
          return (
            <div class="w-posted-decide" role="group" aria-label={approving() ? "Approve the PR" : "Withdraw approval"}>
              <Show when={approving()} fallback={<p class="w-hint">{WITHDRAW_NOTE}</p>}>
                {(a) => (
                  <>
                    <Show when={a().note}>{(note) => <p class="w-hint" role="status">{note()}</p>}</Show>
                    <Show
                      when={a().head !== a().reviewed}
                      fallback={<p>Approves the PR at {shortSha(a().head)}, the commit your review was on.</p>}
                    >
                      <p class="w-posted-warn" role="note">
                        Approves the PR at {shortSha(a().head)}, its head now, which is not {shortSha(a().reviewed)}, the commit your review was on. Look at the commits since before you approve.
                      </p>
                    </Show>
                  </>
                )}
              </Show>
              <textarea
                class="w-textarea"
                aria-label={approving() ? "Approval message" : "Why you withdraw the approval"}
                placeholder={approving() ? "Optional message" : "Required by GitHub"}
                rows={3}
                value={reason()}
                ref={(element: HTMLTextAreaElement) => requestAnimationFrame(() => element.focus())}
                onInput={(e) => setReason(e.currentTarget.value)}
                onKeyDown={formKeys}
              />
              <div class="w-thread-actions">
                <Button variant="primary" disabled={busy() || (!approving() && !reason().trim())} onClick={decide}>
                  {approving() ? (deciding.pending() ? "Approving…" : "Approve on GitHub") : deciding.pending() ? "Withdrawing…" : "Withdraw approval"}
                </Button>
                <Button disabled={deciding.pending()} onClick={closeForm}>
                  Cancel
                </Button>
                <span class="w-hint">⌘↵ {approving() ? "approves" : "withdraws"} · Esc cancels</span>
              </div>
            </div>
          );
        }}
      </Show>
      <FeedbackLine line={deciding.line()} held />
    </section>
  );
}
