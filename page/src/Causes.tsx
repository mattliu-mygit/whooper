import { For, Show } from "solid-js";
import { StatusDot } from "solid-ditto";
import { Details, providerName } from "./Details";
import { RoundsChart } from "./RoundsChart";
import type { PageStore } from "./store";
import { TabHeader } from "./TabHeader";
import { reviewedRef, shortDate, waitingText } from "./text";

/** The newest review of each PR, or of each branch of local work, that waits or failed at cause,
 * which stops every review, newest first, leaving out one the user removed: the reviews the cause
 * holds back. */
export function newestAtCause(store: PageStore, cause: string) {
  const seen = new Set<string>();
  return (store.state.status?.reviews ?? []).filter((review) => {
    // Local work has no PR: its newest review is that of its checkout and branch.
    const key = review.local ? `${review.local.path} ${review.local.branch}` : `${review.repo}#${review.pr}`;
    if (seen.has(key)) return false;
    seen.add(key);
    return (
      !review.removed_by_user &&
      review.submitted === null &&
      review.hold === null &&
      (review.outcome === "waiting" || review.outcome === "failed") &&
      review.cause?.id === cause
    );
  });
}

/**
 * The Causes tab, at /causes and at a cause's own route, /causes/<id>, which Prompting Time opens from
 * a blocker of whooper-status's status format 2: each cause that stops every review, the one the route
 * names first, with since when and the reviews it holds back, each of which opens here, then Whooper's
 * rounds per day, unless the status has no days of them, as an older Whooper's has no rounds_by_day.
 * The header's Check now runs a round, which reviews them again.
 */
export function CausesTab(props: { store: PageStore; cause: string | null }) {
  const store = props.store;
  const causes = () => {
    const ids = (store.state.status?.blockers ?? []).map((blocker) => blocker.id);
    return props.cause && !ids.includes(props.cause) ? [props.cause, ...ids] : ids;
  };
  return (
    <>
      <TabHeader store={store} title="Causes" words="What stops every review" />
      <div class="w-tab-body">
        <Show when={store.state.status}>
          <Show when={causes().length > 0} fallback={<p class="w-empty">Nothing stops reviews now.</p>}>
            <p class="w-tab-hint">A round reviews the waiting pull requests again once the cause is fixed.</p>
            <For each={causes()}>{(id) => <Cause store={store} cause={id} />}</For>
          </Show>
          <Show when={store.state.status?.rounds_by_day?.length ? store.state.status.rounds_by_day : undefined}>{(days) => <RoundsChart days={days()} />}</Show>
        </Show>
      </div>
    </>
  );
}

/** One cause that stops every review: what it is, since when, and the reviews it holds back. */
function Cause(props: { store: PageStore; cause: string }) {
  const store = props.store;
  const reviews = () => newestAtCause(store, props.cause);
  const blocked = () => (store.state.status?.blocked?.id === props.cause ? store.state.status.blocked : null);
  const blocker = () => store.state.status?.blockers.find((b) => b.id === props.cause);
  const summary = () => blocked()?.summary ?? blocker()?.title ?? reviews()[0]?.cause?.summary ?? props.cause;
  const headingId = () => `cause-${props.cause}`;
  return (
    <section class="w-cause" aria-labelledby={headingId()}>
      <h2 id={headingId()}>
        <StatusDot status="error" />
        {summary()}
      </h2>
      <p class="w-row-detail">
        Stops every review{blocked()?.since ? ` · since ${shortDate(blocked()!.since!)}` : ""} · {waitingText(reviews().length)}
      </p>
      <Show when={reviews().length > 0}>
        <ul class="w-cause-reviews" aria-label="Reviews it holds back">
          <For each={reviews()}>
            {(review) => (
              <li>
                <button type="button" class="w-cause-review" onClick={() => store.open(`/reviews/${review.run_id}`)}>
                  <span>{review.title ?? reviewedRef(review)}</span>
                  {/* Its details line, as its row's starts: where it ran, for one on a provider, then
                      what it reviewed, unless that is its title. */}
                  <Show when={review.title || review.provider}>
                    <Details class="w-row-detail" mark={review.provider ? providerName(review.provider) : null} parts={review.title ? reviewedRef(review).split(" · ") : []} />
                  </Show>
                </button>
              </li>
            )}
          </For>
        </ul>
      </Show>
    </section>
  );
}
