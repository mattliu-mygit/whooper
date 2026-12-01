import { createSignal, For, Show } from "solid-js";
import { Button } from "@prompting-time/ui";
import { createFeedback, FeedbackLine } from "../feedback";
import type { PrCheck, PrDetails } from "../protocol";
import type { PageStore } from "../store";
import { shortDate, shortSha } from "../text";
import { Description, opens } from "./Description";

/** The order the PR tab lists checks in: those that need a look first. */
const STATE_ORDER: readonly PrCheck["state"][] = ["failed", "pending", "passed", "skipped"];

/** A reviewer's latest review in words, such as "changes requested". */
const reviewWords = (state: string) => state.replace(/_/g, " ");

/** "1 failed · 1 pending · 2 passed": how many checks are in each state, those with none left out. */
function stateCounts(checks: readonly PrCheck[]): { state: PrCheck["state"]; count: number }[] {
  return STATE_ORDER.map((state) => ({ state, count: checks.filter((check) => check.state === state).length })).filter((part) => part.count > 0);
}

/** One check: its state as a word, red for failed and green for passed, its name, a link that opens
 * it on GitHub, and under a failed one how it failed. */
function CheckRow(props: { check: PrCheck; open(url: string): void }) {
  const name = () => [props.check.workflow, props.check.name ?? "Unnamed check"].filter(Boolean).join(" / ");
  return (
    <li class="pr-check" data-state={props.check.state}>
      <span class="pr-check-state">{props.check.state}</span>
      <span class="pr-check-name">{name()}</span>
      <Show when={props.check.url}>
        {(url) => (
          <Show when={opens(url())} fallback={<span class="pr-check-url">{url()}</span>}>
            <a
              class="w-link"
              href={url()}
              title="Open the check on GitHub"
              onClick={(event) => {
                event.preventDefault();
                props.open(url());
              }}
            >
              Open
            </a>
          </Show>
        )}
      </Show>
      <Show when={props.check.summary}>{(summary) => <p class="pr-check-summary">{summary()}</p>}</Show>
    </li>
  );
}

/** The checks on the PR's head: how many in each state, then each, failed first. */
function Checks(props: { details: PrDetails; reviewedHead: string | null; open(url: string): void }) {
  const items = () => [...props.details.checks.items].sort((a, b) => STATE_ORDER.indexOf(a.state) - STATE_ORDER.indexOf(b.state));
  const head = () => shortSha(props.details.head_sha);
  // The checks ran on the PR's head now, which may be newer than the commit the review read.
  const moved = () => {
    const now = props.details.head_sha;
    const read = props.reviewedHead;
    return now !== null && read !== null && !now.startsWith(read) && !read.startsWith(now);
  };
  return (
    <section class="pr-section" aria-label="Checks">
      <h3>
        Checks <span class="walk-count">· {props.details.checks.total}</span>
      </h3>
      <Show when={head()}>
        {(sha) => (
          <p class="w-hint">
            On {sha()}
            {moved() ? `, the PR's head now; the review read ${shortSha(props.reviewedHead)}.` : ", the commit the review read."}
          </p>
        )}
      </Show>
      <Show when={items().length > 0} fallback={<p class="w-hint">No checks ran on this commit.</p>}>
        <p class="pr-check-counts">
          <For each={stateCounts(items())}>
            {(part, i) => (
              <>
                {i() > 0 ? " · " : ""}
                <span class="pr-check-count" data-state={part.state}>
                  {part.count} {part.state}
                </span>
              </>
            )}
          </For>
        </p>
        <ul class="pr-checks">
          <For each={items()}>{(check) => <CheckRow check={check} open={props.open} />}</For>
        </ul>
        <Show when={props.details.checks.total > items().length}>
          <p class="w-hint">
            Showing {items().length} of {props.details.checks.total}; the rest are on GitHub.
          </p>
        </Show>
      </Show>
    </section>
  );
}

/** The PR's branches, labels, and reviewers, one line each. */
function Facts(props: { details: PrDetails }) {
  const reviewers = () => [
    ...props.details.reviewers.map((r) => `${r.login} ${reviewWords(r.state)}`),
    ...props.details.requested_reviewers.map((who) => `${who} requested`),
  ];
  return (
    <dl class="pr-facts">
      <dt>Branches</dt>
      <dd>
        <Show when={props.details.head_ref && props.details.base_ref} fallback="Unknown">
          <code>{props.details.head_ref}</code> into <code>{props.details.base_ref}</code>
        </Show>
      </dd>
      <dt>Labels</dt>
      <dd>
        <Show when={props.details.labels.length > 0} fallback="None">
          <For each={props.details.labels}>{(label) => <span class="pr-label">{label}</span>}</For>
        </Show>
      </dd>
      <dt>Reviewers</dt>
      <dd>{reviewers().length > 0 ? reviewers().join(" · ") : "None yet"}</dd>
    </dl>
  );
}

/**
 * The Ask panel's PR tab: what GitHub says of the PR beside the review. First when Whooper read it,
 * with Refresh, which reads it again with whooper details and posts nothing; then its branches,
 * labels, and reviewers; the CI checks on its head, failed first with how each failed; and its
 * description as GitHub draws it (or as Markdown before Whooper saved that), or as the exact text
 * with Show raw. A review from before Whooper read PR
 * details shows the description its review read and says Refresh reads the rest.
 */
export function PrTab(props: { store: PageStore }) {
  const store = props.store;
  const shown = () => store.state.shown;
  const details = () => shown()?.pr_details ?? null;
  const description = () => shown()?.description ?? null;
  const [raw, setRaw] = createSignal(false);
  const feedback = createFeedback();
  const opening = createFeedback();
  const refresh = () =>
    void feedback.run("Reading the PR from GitHub…", async () => {
      await store.refreshDetails();
      return { text: "Read the PR from GitHub." };
    });
  const open = (url: string) => void opening.run("Opening the check on GitHub…", async () => (await store.openUrl(url), {}));
  return (
    <div class="pr-tab">
      <p class="pr-read">
        <span class="w-hint">
          {details()
            ? `Read from GitHub ${shortDate(details()!.fetched_at)}.`
            : store.readingDetails()
              ? "Reading this PR's labels, reviewers, and checks from GitHub…"
              : "Whooper hasn't read this PR's labels, reviewers, or checks yet."}
        </span>
        <Button disabled={feedback.pending()} onClick={refresh}>
          {feedback.pending() ? "Refreshing…" : "Refresh"}
        </Button>
      </p>
      <FeedbackLine feedback={feedback} held={false} />
      <FeedbackLine feedback={opening} held={false} />
      <Show when={details()}>
        {(read) => (
          <>
            <Facts details={read()} />
            <Checks details={read()} reviewedHead={shown()?.head_sha ?? null} open={open} />
          </>
        )}
      </Show>
      <section class="pr-section" aria-label="Description">
        <div class="pr-section-head">
          <h3>Description</h3>
          <Show when={description()}>
            <Button aria-pressed={raw() ? "true" : "false"} onClick={() => setRaw(!raw())}>
              Show raw
            </Button>
          </Show>
        </div>
        <Show when={description()} fallback={<p class="w-hint">The PR has no description.</p>}>
          {(text) => (
            <Show when={raw()} fallback={<div class="pr-description"><Description store={store} text={text()} /></div>}>
              <pre class="pr-raw" aria-label="Description as written">
                {text()}
              </pre>
            </Show>
          )}
        </Show>
      </section>
    </div>
  );
}
