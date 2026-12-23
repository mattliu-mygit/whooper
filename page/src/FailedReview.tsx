import { createSignal, For, Show, untrack } from "solid-js";
import { Button, Markdown, StatusDot, Textarea } from "solid-ditto";
import { newestAtCause } from "./Causes";
import { createFeedback, FeedbackLine } from "./feedback";
import { ReviewSteps } from "./ReviewSteps";
import { AskChatView } from "./review/Ask";
import { askStatus, type Shown, type StatusReview } from "./protocol";
import { askThreads, type PageStore } from "./store";
import { answerMarkdown, shortSha, startedText, startOf, startWords, waitingText } from "./text";

/** The PR's title above the card, only for a review without run.json: the header's title row names
 * the PR, its repo, and its author from run.json, so the column would repeat them. */
function ColumnTitle(props: { shown: Shown }) {
  return <Show when={!props.shown.run && props.shown.title}>{(title) => <h1>{title()}</h1>}</Show>;
}

/** A chat's first question, which names its conversation on the screen. */
function chatTitle(chat: { chat: { items: readonly { kind: string; text?: string }[] } }): string {
  return chat.chat.items.find((i) => i.kind === "user")?.text?.split("\n")[0] ?? "Ask why";
}

/** What a running review reviews: the PR, owner/repo#123, or "your local work on search-v2". */
function reviewedWords(shown: Shown): string {
  const run = shown.run;
  if (run?.local) return `your local work on ${run.local.branch}`;
  return run ? `${run.repo}#${run.pr}` : "this pull request";
}

/**
 * A review that failed or waits, which has no findings to draw, as Prompting Time drew it itself
 * before page protocol 2: the PR, the cause whooper-show names, why the review failed as
 * whooper-review recorded it, and the answers to earlier questions. Ask why asks the user's question
 * in the review's newest Ask conversation on eevee-chat, or starts one, which the screen draws with
 * AgentChat, as the Ask panel does, so its answers stay, and its Stop and the approvals its agent's
 * mode asks about work here; the form waits until the turn ends or waits on the user. Answers to
 * asks of the old format, such as about a review that ran on a provider, show as text. The header
 * has Rerun review. A review that waits on a cause
 * that stops every review links to that cause's screen. Once a rerun is queued, what it shows is the
 * previous attempt, and it says so, with how the rerun starts, "Rerun starting…".
 */
/** Whether a queued rerun starts within moments, which its dot shows as running. */
const rerunStarts = (review: StatusReview) => (review.rerun_start === undefined ? review.rerun_runs_now === true : review.rerun_start === "starting");

/** How a queued rerun starts, as Whooper words it, "Rerun starting…"; an older Whooper says only
 * whether the round that runs reviews it. */
const rerunWords = (review: StatusReview, word: string) =>
  review.rerun_words ?? (review.rerun_runs_now ? startWords(word, "starting") : `${word} queued · next round`);

export function FailedReview(props: { store: PageStore; shown: Shown }) {
  const store = props.store;
  const waiting = () => props.shown.outcome === "waiting";
  const [asking, setAsking] = createSignal(false);
  // The first question suits where the review stood when the screen opened.
  const [question, setQuestion] = createSignal(untrack(waiting) ? "Why is this review waiting?" : "Why did this review fail?");
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  // An ask of the old format still being answered, or one that got none, shows once it has its
  // answer; one the page asked shows from its reply until whooper show lists it.
  const answers = () => askThreads(props.shown.asks, store.state.asked).flat().filter((a) => askStatus(a) === "answered");
  const chats = () => props.shown.chats ?? [];
  // The chat Ask why sent its question to, whose turn the form waits for.
  const [waitingOn, setWaitingOn] = createSignal<string | null>(null);
  const turnRuns = () => {
    const chat = chats().find((c) => c.id === waitingOn());
    return !!chat && ["waiting", "running", "stopping"].includes(chat.chat.status);
  };
  const turnAsking = () => busy() || turnRuns();
  const blocking = () => (props.shown.cause?.scope === "all" ? props.shown.cause : null);
  // The rerun whooper-reviews lists for this review, queued and not yet started.
  const rerun = () =>
    (store.state.listed?.reviews ?? store.state.status?.reviews ?? []).find((review) => review.run_id === props.shown.run_id && review.rerun_queued_at);
  // The PRs whose newest review waits or failed at the same cause, which the cause's screen lists.
  const sameCause = () => {
    const cause = blocking();
    return cause ? newestAtCause(store, cause.id).length : 0;
  };

  async function ask(event: SubmitEvent) {
    event.preventDefault();
    const text = question().trim();
    if (!text || turnAsking()) return;
    setBusy(true);
    setError(null);
    try {
      const newest = chats().at(-1);
      if (newest) {
        await store.chat(newest.id).send(text);
        setWaitingOn(newest.id);
      } else {
        const started = await store.askInPanel(text, null);
        if ("chat" in started) setWaitingOn(started.chat);
      }
      setQuestion("");
      setAsking(false);
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setBusy(false);
    }
  }

  return (
    <section class="w-column">
      <ColumnTitle shown={props.shown} />
      {/* Tinted red like the verdict banner a finished review opens on: failed, or blocked by a cause. */}
      <section class="w-card w-failed verdict-banner" data-tone="error" aria-labelledby="failed-review-heading">
        <Show when={rerun()}>
          {(queued) => (
            <p class="w-rerun">
              <StatusDot status={rerunStarts(queued()) ? "running" : "idle"} />
              {rerunWords(queued(), "Rerun")}
            </p>
          )}
        </Show>
        <h2 id="failed-review-heading">
          <StatusDot status="error" />
          {rerun() ? "Previous attempt · " : ""}
          {waiting() ? `Waiting · ${props.shown.cause?.summary ?? "blocked"}` : "Review failed"}
        </h2>
        <Show when={!waiting() && props.shown.cause}>{(cause) => <p>{cause().summary}</p>}</Show>
        <Show when={waiting()}>
          <p>Whooper stopped its round when this cause stopped every review, so this review waits for the next round.</p>
        </Show>
        <Show
          when={props.shown.failure?.trim()}
          fallback={
            <Show when={!waiting() && !props.shown.cause}>
              <p>Whooper didn't record why this review failed.</p>
            </Show>
          }
        >
          {(failure) => (
            <pre class="w-log" tabindex="0" aria-label="Why it failed">
              {failure()}
            </pre>
          )}
        </Show>
        <Show when={props.shown.failure_log}>
          {(log) => (
            <p class="w-hint">
              Everything it printed: <code>{log()}</code>
            </p>
          )}
        </Show>
        <ReviewSteps shown={props.shown} />
        <div class="w-thread-actions">
          <Button disabled={asking() || turnAsking()} onClick={() => setAsking(true)}>
            {turnAsking() ? "Asking…" : "Ask why"}
          </Button>
          <Show when={blocking()}>
            {(cause) => <Button onClick={() => store.open(`/causes/${cause().id}`)}>See all {waitingText(sameCause())}</Button>}
          </Show>
        </div>
        <Show when={asking()}>
          <form class="w-ask" onSubmit={(event) => void ask(event)}>
            <Textarea label="Question" rows={2} value={question()} disabled={turnAsking()} onInput={(e) => setQuestion(e.currentTarget.value)} />
            <div class="w-thread-actions">
              <Button type="submit" variant="primary" disabled={turnAsking() || !question().trim()}>
                {turnAsking() ? "Asking…" : "Ask"}
              </Button>
              <Button disabled={turnAsking()} onClick={() => setAsking(false)}>
                Cancel
              </Button>
              <span class="w-hint">Whooper's agent answers from the review's record. Nothing posts.</span>
            </div>
          </form>
        </Show>
        <Show when={error()}>
          {(text) => (
            <p class="w-error" role="alert">
              {text()}
            </p>
          )}
        </Show>
      </section>
      <Show when={answers().length > 0}>
        <section class="w-card" aria-labelledby="failed-review-answers">
          <h2 id="failed-review-answers">Answers</h2>
          <ol class="w-answers" aria-labelledby="failed-review-answers">
            <For each={answers()}>
              {(entry) => (
                <li class="w-answer">
                  <p class="w-answer-question">{entry.question}</p>
                  <Markdown content={answerMarkdown(entry.answer ?? "")} />
                </li>
              )}
            </For>
          </ol>
        </section>
      </Show>
      {/* By id, so a new read of a chat passes AgentChat its new state rather than drawing it again. */}
      <For each={chats().map((c) => c.id)}>
        {(id) => (
          <Show when={chats().find((c) => c.id === id)}>
            {(chat) => (
              <section class="w-card failed-review-chat" aria-label={`Conversation: ${chatTitle(chat())}`}>
                <AskChatView store={store} chat={chat()} drafts={false} />
              </section>
            )}
          </Show>
        )}
      </For>
    </section>
  );
}

/**
 * A review the review agent declined, whose findings.json says skipped: the PR, why the agent skipped
 * it, and Review anyway, which queues a full review the agent may not skip and asks whooper run to start
 * it now, in place of a walkthrough with nothing in it. Its line says at once that it starts one, then
 * whether it started or waits, or "Failed:" and why. Once the review is queued, the card says how it
 * starts.
 */
export function NotReviewed(props: { store: PageStore; shown: Shown }) {
  const store = props.store;
  const feedback = createFeedback();
  const reason = () => props.shown.findings?.skip_reason?.trim() || "The review agent didn't say why.";
  // The review whooper-reviews lists for this run, with the rerun it queued, not yet started.
  const queued = () =>
    (store.state.listed?.reviews ?? store.state.status?.reviews ?? []).find((review) => review.run_id === props.shown.run_id && review.rerun_queued_at);
  const busy = () => store.held() || feedback.pending();
  const reviewAnyway = () => {
    if (store.heldNow()) return;
    void feedback.run("Starting a full review…", async () => {
      const printed = await store.reviewAnyway();
      return { text: startedText([startOf(printed)], "full review") };
    });
  };
  return (
    <section class="w-column">
      <ColumnTitle shown={props.shown} />
      <section class="w-card w-failed verdict-banner" data-tone="attention" aria-labelledby="not-reviewed-heading">
        <Show when={queued()}>
          {(rerun) => (
            <p class="w-rerun">
              <StatusDot status={rerunStarts(rerun()) ? "running" : "idle"} />
              {rerunWords(rerun(), rerun().rerun_forced ? "Full review" : "Rerun")}
            </p>
          )}
        </Show>
        <h2 id="not-reviewed-heading">
          <StatusDot status="idle" />
          Not reviewed
        </h2>
        <p>Whooper's review agent skipped this pull request:</p>
        <blockquote class="w-not-reviewed-reason">{reason()}</blockquote>
        <div class="w-thread-actions">
          <Button variant="primary" disabled={busy() || queued() !== undefined} onClick={reviewAnyway}>
            Review anyway
          </Button>
          <span class="w-hint">Starts a full review now, or as soon as a slot frees. Nothing posts.</span>
        </div>
        <FeedbackLine feedback={feedback} held={busy()} />
      </section>
    </section>
  );
}

/**
 * A review whose PR GitHub merged or closed before the review got its commits: nothing was left to
 * review, which is no failure, so the card says so in Whooper's words, such as "Merged before the
 * review started · nothing to review", with no Ask why or Rerun.
 */
export function NothingToReview(props: { shown: Shown }) {
  return (
    <section class="w-column">
      <ColumnTitle shown={props.shown} />
      <section class="w-card w-failed" aria-labelledby="nothing-to-review-heading">
        <h2 id="nothing-to-review-heading">
          <StatusDot status="idle" />
          {props.shown.nothing_to_review ?? "Merged or closed before the review started · nothing to review"}
        </h2>
        <p>GitHub no longer had the pull request open when Whooper went to fetch its commits, so Whooper didn't review it.</p>
      </section>
    </section>
  );
}

/** The review that runs, with its steps so far: its findings open here once it finishes. */
export function RunningReview(props: { shown: Shown }) {
  return (
    <section class="w-column">
      <ColumnTitle shown={props.shown} />
      <section class="w-card w-failed">
        <h2 id="running-review-heading">
          <StatusDot status="running" />
          Reviewing…
        </h2>
        <p>
          Whooper is reviewing {reviewedWords(props.shown)}
          {props.shown.head_sha ? ` at ${shortSha(props.shown.head_sha)}` : ""}. Its findings open here when it finishes.
        </p>
        <ReviewSteps shown={props.shown} />
      </section>
    </section>
  );
}
