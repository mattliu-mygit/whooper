import { createMemo, createSignal, createUniqueId, For, Show } from "solid-js";
import { Button, Markdown } from "@prompting-time/ui";
import { createFeedback, FeedbackLine, type Said } from "./feedback";
import { addedComment, draftFindings, type PageStore } from "./store";
import { kindLabel, TITLE } from "./text";

/**
 * One draft comment, Whooper's finding or one added, the user's own ("You") or an Ask answer ("From
 * Ask"), wherever the review draws it: under its line in the walkthrough's code and in the Diff, or in
 * a card for a line the diff doesn't show. Its buttons are Leave out, which dims it and folds it to
 * one line with Include to bring it back; Edit, whose editor saves on ⌘↵ and cancels on Esc; Ask
 * about this, for Whooper's findings, whose box asks on ⌘↵; and Discard, for added ones, which deletes it from the drafts
 * (whooper draft remove), so the card goes and the Submit and decision bars say "Discarded.". Each
 * change goes to the host as a whooper-draft request, the card's line says "Leaving out…" or
 * "Discarding…" until the host answers and then what it did or "Failed:" and why, and the drafts the
 * host answers with are what every card and the Submit count show. While the review takes no more
 * changes, the buttons that change it are disabled and the card says why. The editor and question
 * box keep their text for as long as the card lives, which the diff keeps across its rebuilds.
 */
export function DraftThread(props: { store: PageStore; findingId: string }) {
  const store = props.store;
  const finding = createMemo(() => {
    const review = store.state.review;
    return review ? draftFindings(review).find((f) => f.id === props.findingId) : undefined;
  });
  const choice = () => store.state.review?.drafts.findings[props.findingId];
  const locked = () => store.locked();
  const lockedWhy = () =>
    store.earlier() ? "A newer review replaced this one, so its drafts no longer change." : "The review was submitted, so its drafts no longer change.";
  const lockedId = createUniqueId();
  const feedback = createFeedback();
  // While the host has not answered, the card shows the user's Include or Leave out.
  const [pendingInclude, setPendingInclude] = createSignal<boolean | null>(null);
  const included = () => pendingInclude() ?? choice()?.included ?? false;
  const text = () => choice()?.text ?? finding()?.draft ?? "";
  const [editing, setEditing] = createSignal(false);
  const [edited, setEdited] = createSignal("");
  const [asking, setAsking] = createSignal(false);
  const [question, setQuestion] = createSignal("");
  // Ask runs apart from the other changes, which stay usable while Whooper's agent answers.
  const [askBusy, setAskBusy] = createSignal(false);
  const [askError, setAskError] = createSignal("");
  const busy = () => feedback.pending();
  const changeOff = () => busy() || locked();
  let editButton: HTMLButtonElement | undefined;

  /** Runs one change on the card's feedback line; resolves false when it failed or another ran. */
  async function change(pending: string, work: () => Promise<Said>) {
    let ok = false;
    await feedback.run(pending, async () => {
      const said = await work();
      ok = true;
      return said;
    });
    return ok;
  }

  async function include(next: boolean) {
    if (feedback.busy()) return;
    setPendingInclude(next);
    await change(next ? "Including…" : "Leaving out…", async () => {
      await store.changeDraft({ op: next ? "include" : "leave-out", finding: props.findingId });
      return { text: next ? "Included." : "Left out." };
    });
    setPendingInclude(null);
  }

  function edit() {
    setEdited(text());
    setEditing(true);
    feedback.clear();
  }

  function stopEditing() {
    setEditing(false);
    requestAnimationFrame(() => editButton?.focus());
  }

  async function save() {
    if (feedback.busy()) return;
    const saved = await change("Saving…", async () => {
      await store.changeDraft({ op: "text", finding: props.findingId, text: edited() });
      return { text: "Saved." };
    });
    if (saved) stopEditing();
  }

  async function discard() {
    if (feedback.busy()) return;
    // On success the drafts no longer hold the comment, so the card goes and the bars say so.
    await change("Discarding…", async () => ({ text: await store.discard(props.findingId) }));
  }

  // Another Ask, in the Ask panel or another card, does not disable this one: whooper ask gives each
  // its own number, so they run side by side.
  const canAsk = () => !askBusy() && question().trim() !== "";
  // Whether this card's Ask runs, read at once, since Solid applies setAskBusy only at its next flush
  // and a second ⌘↵ can land before that.
  let askRunning = false;

  /** Asks text, the question box's, which ⌘↵ passes as typed, since the box's last input may not have
   * reached question() yet. */
  async function ask(text = question()) {
    if (askRunning || !text.trim()) return;
    askRunning = true;
    setAskBusy(true);
    try {
      await store.ask(text, props.findingId);
      setAskError("");
      setQuestion("");
      setAsking(false);
    } catch (e) {
      setAskError((e as Error).message);
    } finally {
      askRunning = false;
      setAskBusy(false);
    }
  }

  /** Whether the comment goes out, and why one is left out that the user didn't leave out: Whooper
   * can't post it, or leaves a run's comments out until the user picks (submit::read_drafts). */
  const inclusion = () => {
    if (included()) return "included";
    if (finding()?.in_diff === false) return "left out: line isn't in the PR's diff";
    if (choice() === undefined) return "left out by default: the review isn't safe to approve, so you pick";
    return "left out";
  };
  const place = () => `${finding()?.path.split("/").pop()}:${finding()?.line}`;
  const describedBy = () => (locked() ? lockedId : undefined);

  return (
    <Show when={finding()}>
      {(f) => {
        const own = () => f().kind === "comment";
        // Who wrote it: Whooper, the user, or Whooper's agent in an Ask answer the user added.
        const who = () => (addedComment(store.state.review!, props.findingId)?.origin === "ask" ? "From Ask" : "You");
        const meta = () => (own() ? `${who()} · draft comment` : `${TITLE}'s draft comment · ${kindLabel(f().kind)}`);
        return (
          <section
            class={!included() && !editing() ? "w-thread w-thread-folded" : "w-thread"}
            aria-label={`Draft comment on ${place()}`}
            data-included={included() ? "yes" : "no"}
          >
            <div class="w-thread-head">
              <p class="w-thread-meta">
                {meta()} · {place()} · {inclusion()}
              </p>
              <Show when={!included() && !editing()}>
                <span class="w-thread-summary">{own() ? text() : f().title}</span>
              </Show>
              {/* One button for both, so the focus stays on it as the card folds and unfolds. */}
              <Show when={!editing()}>
                <Button disabled={changeOff()} aria-describedby={describedBy()} onClick={() => include(!included())}>
                  {included() ? "Leave out" : "Include"}
                </Button>
              </Show>
            </div>
            <Show when={editing()}>
              <textarea
                class="w-textarea"
                aria-label="Comment"
                rows={Math.min(12, Math.max(4, edited().split("\n").length + 1))}
                value={edited()}
                ref={(element: HTMLTextAreaElement) => requestAnimationFrame(() => element.focus())}
                onInput={(e) => setEdited(e.currentTarget.value)}
                onKeyDown={(event) => {
                  if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) {
                    event.preventDefault();
                    void save();
                  } else if (event.key === "Escape" && !busy()) {
                    // Ahead of the walkthrough's Esc, which would close the open place.
                    event.preventDefault();
                    event.stopPropagation();
                    stopEditing();
                  }
                }}
              />
            </Show>
            <Show when={included() && !editing()}>
              <div class="w-thread-body">
                <Markdown content={text()} />
              </div>
            </Show>
            <div class="w-thread-actions">
              <Show
                when={editing()}
                fallback={
                  <>
                    <Show when={included()}>
                      <Button ref={(element: HTMLButtonElement) => (editButton = element)} disabled={changeOff()} aria-describedby={describedBy()} onClick={edit}>
                        Edit
                      </Button>
                      <Show when={!own()}>
                        <Button disabled={askBusy()} onClick={() => setAsking(true)}>
                          Ask about this
                        </Button>
                      </Show>
                    </Show>
                    <Show when={own()}>
                      <Button disabled={changeOff()} aria-describedby={describedBy()} onClick={discard}>
                        Discard
                      </Button>
                    </Show>
                  </>
                }
              >
                <Button variant="primary" disabled={busy()} onClick={save}>
                  {busy() ? "Saving…" : "Save"}
                </Button>
                <Button disabled={busy()} onClick={stopEditing}>
                  Cancel
                </Button>
                <span class="w-hint">⌘↵ saves · Esc cancels</span>
              </Show>
              <Show when={locked()}>
                <span id={lockedId} class="w-hint">
                  {lockedWhy()}
                </span>
              </Show>
            </div>
            <FeedbackLine feedback={feedback} held />
            <Show when={asking()}>
              <div class="w-ask">
                <textarea
                  class="w-textarea"
                  aria-label="Question about this finding"
                  placeholder="Ask Whooper about this finding"
                  rows={2}
                  value={question()}
                  onInput={(e) => setQuestion(e.currentTarget.value)}
                  onKeyDown={(event) => {
                    if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) {
                      event.preventDefault();
                      void ask(event.currentTarget.value);
                    }
                  }}
                />
                <div class="w-thread-actions">
                  <Button variant="primary" disabled={!canAsk()} onClick={() => void ask()}>
                    {askBusy() ? "Asking…" : "Ask"}
                  </Button>
                  <Button disabled={askBusy()} onClick={() => setAsking(false)}>
                    Cancel
                  </Button>
                  <span class="w-hint">⌘↵ asks · Whooper's agent answers from the review's record. Nothing posts.</span>
                </div>
                <Show when={askError()}>
                  <p class="w-error" role="alert">
                    {askError()}
                  </p>
                </Show>
              </div>
            </Show>
            <For each={store.state.answers[props.findingId] ?? []}>
              {(entry) => (
                <div class="w-answer">
                  <p class="w-answer-question">{entry.question}</p>
                  <p class="w-answer-text">{entry.answer}</p>
                </div>
              )}
            </For>
          </section>
        );
      }}
    </Show>
  );
}
