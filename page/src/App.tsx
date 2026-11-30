import { createEffect, createSignal, Match, Show, Switch, untrack } from "solid-js";
import { CausesTab } from "./Causes";
import { FailedReview, RunningReview } from "./FailedReview";
import { ReviewScreen } from "./Review";
import { ReviewHeader } from "./ReviewHeader";
import { createListFilters, PastTab, ReviewsTab, waitingCount } from "./Reviews";
import { AskPanel, createAsk, SelectionBar } from "./review/Ask";
import { createReviewMemory, type LastLook } from "./review/memory";
import { OverviewReview, type ReviewMode } from "./review/OverviewReview";
import { createReviewViews } from "./review/views";
import { SettingsTab } from "./Settings";
import { Sidebar, type Tab } from "./Sidebar";
import type { PageStore } from "./store";
import { TITLE } from "./text";

/**
 * The route Prompting Time opened, and nothing until it opens one, beside the page's own sidebar of
 * tabs: the Reviews tab at /, which Prompting Time opens from Whooper's name, Past reviews at /past,
 * Causes at /causes and at a cause's route, and Settings at /settings. A review shows Back to the list, its header, then its
 * diff when it finished with findings, or the screen for a review that runs, waits, or failed, with the
 * tab whose list holds it marked. The lists keep their search and folded sections while a review shows. Each review stays
 * mounted while its run stays the same, so a new read of the same run updates it in place. A finished
 * review that wrote an overview opens on its walkthrough, and the header switches it to its diff.
 * While a review shows, the tabs fold to a rail, an arrow and "Whooper · 2 waiting on you" turned
 * 90 degrees as Prompting Time's All work rail, so only the walkthrough's own navigator stays beside
 * the review. A click on the rail unfolds them with the review still open, and « at their top folds
 * them again; each review opens folded, and a list's route, as Back to the list opens, shows the tabs.
 * What the page remembers about the reviews, and the views turned off, last as long as the page.
 */
export function App(props: { store: PageStore }) {
  const store = props.store;
  const memory = createReviewMemory();
  const views = createReviewViews();
  const review = () => {
    const place = store.place();
    return place?.kind === "review" ? place.runId : null;
  };
  const cause = () => {
    const place = store.place();
    return place?.kind === "cause" ? place.cause : null;
  };
  const filters = createListFilters();
  // Whether the user unfolded the tabs over the open review; each review the page opens, the same one
  // again after a list among them, opens folded.
  const [unfolded, setUnfolded] = createSignal(false);
  createEffect(review, () => {
    setUnfolded(false);
  });
  const railed = () => review() !== null && !unfolded();
  const railWords = () => {
    const waiting = waitingCount(store);
    return waiting > 0 ? `${TITLE} · ${waiting} waiting on you` : TITLE;
  };
  /** The list a review belongs to: Reviews while it is its PR's newest and the user did not remove it,
   * as whooper-reviews or the 30 days whooper-status lists say, else Past reviews; Reviews for a review
   * neither lists. */
  const listOf = (runId: string): Tab => {
    const listed = store.state.listed?.reviews.find((review) => review.run_id === runId);
    if (listed) return listed.item ? "reviews" : "past";
    const reviews = store.state.status?.reviews ?? [];
    const at = reviews.findIndex((review) => review.run_id === runId);
    if (at < 0) return "reviews";
    const review = reviews[at];
    const replaced = reviews.slice(0, at).some((newer) => newer.repo === review.repo && newer.pr === review.pr);
    return review.removed_by_user || replaced ? "past" : "reviews";
  };
  const tab = (): Tab => {
    const place = store.place();
    if (place?.kind === "past") return "past";
    if (place?.kind === "causes" || place?.kind === "cause") return "causes";
    if (place?.kind === "settings") return "settings";
    if (place?.kind === "review") return listOf(place.runId);
    return "reviews";
  };
  return (
    <Show when={store.place()}>
      <div class="w-app" data-railed={railed() ? "" : undefined}>
        <Show
          when={!railed()}
          fallback={
            <button type="button" class="w-rail" aria-expanded="false" title="Show the tabs" onClick={() => setUnfolded(true)}>
              <span aria-hidden="true">»</span>
              <span class="w-rail-label">{railWords()}</span>
            </button>
          }
        >
          <Sidebar store={store} tab={tab()} onFold={review() ? () => setUnfolded(false) : undefined} />
        </Show>
        <main class="w-main">
          <Switch>
            <Match when={store.place()?.kind === "home"}>
              <ReviewsTab store={store} filters={filters} />
            </Match>
            <Match when={store.place()?.kind === "past"}>
              <PastTab store={store} filters={filters} />
            </Match>
            <Match when={store.place()?.kind === "causes"}>
              <CausesTab store={store} cause={null} />
            </Match>
            <Match when={store.place()?.kind === "settings"}>
              <SettingsTab store={store} />
            </Match>
            <Match when={review()} keyed>
              {(runId: string) => {
                const [mode, setMode] = createSignal<ReviewMode>("walkthrough");
                // What the user opened of this pull request before, remembered once whooper-status lists the run.
                const [look, setLook] = createSignal<LastLook | null | undefined>(undefined);
                createEffect(
                  () => {
                    const entry = store.entry();
                    return entry ? { run_id: entry.run_id, repo: entry.repo, pr: entry.pr, pr_head_sha: entry.pr_head_sha } : null;
                  },
                  (entry) => {
                    if (entry && untrack(look) === undefined) setLook(memory.rememberLook(entry));
                  },
                );
                const withOverview = () => store.state.review?.run_id === runId && store.state.review.overview !== null;
                // A finished review's Ask panel and selection bar, which the review's content holds.
                const reviewed = () => store.state.review?.run_id === runId;
                const ask = createAsk(store);
                let content: HTMLDivElement | undefined;
                return (
                <div class="w-page">
                  <ReviewHeader
                    store={store}
                    back={() => store.open(listOf(runId) === "past" ? "/past" : "/")}
                    modes={withOverview() ? { mode: mode(), onMode: setMode, views } : undefined}
                  />
                  <div class="w-page-body" data-ask={reviewed() ? "" : undefined}>
                    <div class="w-page-content" ref={(element: HTMLDivElement) => (content = element)}>
                      <Show
                        when={store.state.shown?.run_id === runId ? store.state.shown : null}
                        fallback={
                          <Show when={store.state.loadError} fallback={<p class="w-hint w-column" role="status">Reading the review…</p>}>
                            {(error) => (
                              <p class="w-error w-column" role="alert">
                                {error()}
                              </p>
                            )}
                          </Show>
                        }
                      >
                        {(shown) => (
                          <Switch>
                            <Match when={withOverview()}>
                              <OverviewReview store={store} memory={memory} views={views} look={look() ?? null} mode={mode()} onMode={setMode} />
                            </Match>
                            <Match when={store.state.review?.run_id === runId}>
                              <ReviewScreen store={store} />
                            </Match>
                            <Match when={shown().outcome === "running"}>
                              <RunningReview shown={shown()} />
                            </Match>
                            <Match when={true}>
                              <FailedReview store={store} shown={shown()} />
                            </Match>
                          </Switch>
                        )}
                      </Show>
                    </div>
                    <Show when={reviewed()}>
                      <AskPanel ask={ask} />
                      <SelectionBar ask={ask} root={() => content} />
                    </Show>
                  </div>
                </div>
                );
              }}
            </Match>
            <Match when={cause()} keyed>
              {(id: string) => <CausesTab store={store} cause={id} />}
            </Match>
          </Switch>
        </main>
      </div>
    </Show>
  );
}
