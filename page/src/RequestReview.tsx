import { createSignal, For, Show } from "solid-js";
import { Button } from "solid-ditto";
import type { RequestedPr, RequestResult } from "./protocol";
import type { PageStore } from "./store";
import { createFeedback, FeedbackLine } from "./feedback";
import { plural, startedText, type Started } from "./text";

/** How whooper request names a PR, and how --pick takes it. */
const refOf = (pr: RequestedPr) => `${pr.repo}#${pr.pr}`;

/** A preview row's detail line: the repo's name and number, the author, its state, and its notes,
 * such as "widgets#102 · @jamie · open · reviewed at this head". */
function detailOf(pr: RequestedPr): string {
  const name = `${pr.repo.split("/").pop()}#${pr.pr}`;
  // A merged or closed PR's note, "merged on GitHub, so not queued", takes the place of its state.
  const stateNote = pr.notes.find((note) => note.startsWith(pr.state));
  return [name, pr.author ? `@${pr.author}` : null, stateNote ?? pr.state, ...pr.notes.filter((note) => note !== stateNote)].filter(Boolean).join(" · ");
}

/** A preview row's place in its stack, "2 of 4", or nothing for a PR alone. */
const placeOf = (pr: RequestedPr) => (pr.stack.size > 1 ? `${pr.stack.position} of ${pr.stack.size}` : "");

/**
 * The Reviews tab's Request a review: a click opens a box where the user types PR or stack links,
 * owner/repo#123, #123, or a description, such as "the ledger rows stack by jamie". Enter or Find runs
 * whooper request, saying "Finding the stack…" at once, then lists what it found in stack order, bottom
 * first: a checkbox, the place in the stack, the title, and the repo's name and number, author, state,
 * and notes, such as "reviewed at this head". The boxes start as whooper request selects, and a PR it
 * can't queue, such as a merged one, has its box disabled and says why. Queue 3 reviews queues the
 * checked ones, and whooper request asks whooper run to start them now, so one button does it; Review
 * again after new commits, checked at first, has a sync review each again once new commits change its
 * code (whooper request --rereview). The box
 * closes and its line says which started and which wait, "Started 2 reviews.", and the queued PRs show
 * in Reviewing as "Review starting…", then as reviews that run. Esc, Cancel, or the
 * button closes the box; why anything failed shows as "Failed:" in red.
 */
export function RequestReview(props: { store: PageStore }) {
  const store = props.store;
  const feedback = createFeedback();
  const [open, setOpen] = createSignal(false);
  const [text, setText] = createSignal("");
  const [found, setFound] = createSignal<RequestResult | null>(null);
  const [picked, setPicked] = createSignal<ReadonlySet<string>>(new Set());
  // Review again after new commits: whooper request --rereview, which a request from an agent session
  // leaves off, as it asks for each review it wants.
  const [rereview, setRereview] = createSignal(true);
  let input: HTMLInputElement | undefined;

  const close = () => {
    setOpen(false);
    setFound(null);
  };
  const toggle = () => {
    if (open()) return close();
    feedback.clear();
    setOpen(true);
    queueMicrotask(() => input?.focus());
  };

  async function find(event: Event) {
    event.preventDefault();
    const asked = text().trim();
    if (!asked || feedback.busy()) return;
    setFound(null);
    await feedback.run("Finding the stack…", async () => {
      const result = await store.findRequest(asked);
      setFound(result);
      setPicked(new Set(result.prs.filter((pr) => pr.selected).map(refOf)));
      const queueable = result.prs.filter((pr) => pr.queueable).length;
      return { text: queueable === 0 ? "None of these can be queued." : undefined };
    });
  }

  const check = (pr: RequestedPr, on: boolean) => {
    const next = new Set(picked());
    if (on) next.add(refOf(pr));
    else next.delete(refOf(pr));
    setPicked(next);
  };

  async function queue() {
    const result = found();
    const picks = result?.prs.filter((pr) => picked().has(refOf(pr))).map(refOf) ?? [];
    if (!result || picks.length === 0 || feedback.busy()) return;
    // The PRs found, by reference, so whooper request reads the same stacks again without the agent.
    const refs = result.prs.map(refOf).join(" ");
    await feedback.run(`Starting ${plural(picks.length, "review")}…`, async () => {
      const { queued: count, started, paused, stopped, refused } = await store.queueRequest(refs, picks, rereview());
      // Nothing queued keeps the box open, with why under it.
      if (count === 0) throw new Error(refused.join("\n"));
      close();
      const failed = refused.length > 0 ? refused.join("\n") : undefined;
      const waits: Started = paused ? "paused" : stopped ? "stopped" : "queued";
      const starts: Started[] = Array.from({ length: count }, (_, i) => (i < started ? "started" : waits));
      return { text: startedText(starts, "review"), failed };
    });
  }

  const count = () => picked().size;

  return (
    <div class="w-request" onKeyDown={(e) => e.key === "Escape" && open() && (e.preventDefault(), close())}>
      <div class="w-request-bar">
        <Button aria-expanded={open() ? "true" : "false"} onClick={toggle}>
          Request a review
        </Button>
      </div>
      <Show when={open()}>
        <div class="w-request-box" role="region" aria-label="Request a review">
          <form class="w-request-form" onSubmit={(e) => void find(e)}>
            <input
              ref={(element: HTMLInputElement) => (input = element)}
              class="pt-input w-request-input"
              type="text"
              aria-label="Pull requests to review"
              placeholder="PR or stack links, owner/repo#123, #123, or a description, such as “the ledger rows stack by jamie”"
              value={text()}
              onInput={(e) => setText(e.currentTarget.value)}
            />
            <Button variant="primary" type="submit" disabled={feedback.pending() || !text().trim()}>
              Find
            </Button>
          </form>
          <Show when={found()}>
            {(result) => (
              <>
                <ul class="w-request-list" aria-label="Pull requests found">
                  <For each={result().prs}>
                    {(pr) => (
                      <li class="w-request-row" data-pr={refOf(pr)}>
                        <input
                          type="checkbox"
                          class="w-row-check"
                          aria-label={`Queue ${pr.title}`}
                          disabled={!pr.queueable}
                          checked={picked().has(refOf(pr))}
                          onClick={(e) => check(pr, e.currentTarget.checked)}
                        />
                        <span class="w-request-place">{placeOf(pr)}</span>
                        <span class="w-request-text">
                          <span class="w-row-title">{pr.title}</span>
                          <span class="w-row-detail">{detailOf(pr)}</span>
                        </span>
                      </li>
                    )}
                  </For>
                </ul>
                <Show when={result().notes.length > 0}>
                  <p class="w-row-detail">{result().notes.join(" · ")}</p>
                </Show>
                <div class="w-request-actions">
                  <label class="w-request-again">
                    <input type="checkbox" checked={rereview()} onClick={(e) => setRereview(e.currentTarget.checked)} />
                    Review again after new commits
                  </label>
                  <Button variant="primary" disabled={count() === 0 || feedback.pending()} onClick={() => void queue()}>
                    {`Queue ${plural(count(), "review")}`}
                  </Button>
                  <Button onClick={close}>Cancel</Button>
                </div>
              </>
            )}
          </Show>
        </div>
      </Show>
      <FeedbackLine feedback={feedback} held={false} />
    </div>
  );
}
