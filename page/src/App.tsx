import { createEffect, createMemo, createSignal, Match, Show, Switch, untrack } from "solid-js";
import { CausesTab } from "./Causes";
import { ProcessesTab } from "./Processes";
import { FailedReview, NothingToReview, NotReviewed, RunningReview } from "./FailedReview";
import { ReviewScreen } from "./Review";
import { ReviewHeader } from "./ReviewHeader";
import { createListFilters, PastTab, ReviewsTab, waitingCount } from "./Reviews";
import { AskPanel, createAsk, SelectionBar } from "./review/Ask";
import { createFind, FindBar, FindScope, type OtherView } from "./review/find";
import { ExplainScope } from "./review/CodeExplain";
import { countIn, diffTexts, walkthroughTexts } from "./review/findText";
import { createReviewMemory, type LastLook } from "./review/memory";
import { OverviewReview, type ReviewMode } from "./review/OverviewReview";
import { createReviewViews } from "./review/views";
import { createNarrowFold } from "solid-ditto";
import { SettingsTab } from "./Settings";
import { createStackPanel, StackPanel } from "./StackPanel";
import { RailSlots } from "./rails";
import { Sidebar, type Tab } from "./Sidebar";
import type { Review } from "./protocol";
import type { PageStore } from "./store";
import { TITLE } from "./text";

/** Under this width the page folds its tabs to the rail on every route, not only beside a review:
 * 48rem, 768 px, leaves a list 34.5rem beside the tabs. */
const NARROW_APP_REM = 48;

/**
 * The route Prompting Time opened, and nothing until it opens one, beside the page's own sidebar of
 * tabs: the Reviews tab at /, which Prompting Time opens from Wooper's name, Past reviews at /past,
 * Causes at /causes and at a cause's route, and Settings at /settings. A review shows Back to the list, its header, then its
 * diff when it finished with findings, or the screen for a review that runs, waits, or failed, with the
 * tab whose list holds it marked. The lists keep their search and folded sections while a review shows. Each review stays
 * mounted while its run stays the same, so a new read of the same run updates it in place. A finished
 * review that wrote an overview opens on its walkthrough, and the header switches it to its diff.
 * While a review shows, the tabs fold to a rail, an arrow and "Wooper · 2 waiting on you" turned
 * 90 degrees as Prompting Time's All work rail, so only the walkthrough's own navigator stays beside
 * the review. A click on the rail unfolds them with the review still open, and « at their top folds
 * them again; each review opens folded, and a list's route, as Back to the list opens, shows the tabs,
 * unless a stack's panel shows, which folds them too. In a page under NARROW_APP_REM wide, every
 * route shows the rail, and each route opened there folds the tabs again.
 * ⌘F opens a review's find bar (FindBar), which counts the other of Walkthrough and Diff too.
 * What the page remembers about the reviews, and the views turned off, last as long as the page.
 * A stack's panel shows at the right of the list or the review, and stays open as the user opens one
 * review of the stack after another; only one of it and a review's Ask panel shows at a time.
 */
export function App(props: { store: PageStore }) {
  const store = props.store;
  const memory = createReviewMemory();
  // The stack panel at the right stays open while the user opens one review of the stack after another.
  const stackPanel = createStackPanel();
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
  // A page too narrow for the tabs beside a list, as Prompting Time's plugin pane often is, folds
  // them to the rail on every route.
  const fit = createNarrowFold(NARROW_APP_REM);
  // Whether the user unfolded the tabs over the open review or a stack's panel; each review the page
  // opens, the same one again after a list among them, and each stack's panel opens them folded. In
  // a narrow page, each route the user opens folds them again.
  const [unfolded, setUnfolded] = createSignal(false);
  createEffect(
    () => [review(), stackPanel.shown(), fit.narrow() ? store.place() : null],
    () => {
      setUnfolded(false);
    },
  );
  const railable = () => review() !== null || stackPanel.shown() !== null || fit.narrow();
  const railed = () => railable() && !unfolded();
  const railWords = () => {
    const waiting = waitingCount(store);
    return waiting > 0 ? `${TITLE} · ${waiting} waiting on you` : TITLE;
  };
  const tab = (): Tab => {
    const place = store.place();
    if (place?.kind === "past") return "past";
    if (place?.kind === "causes" || place?.kind === "cause") return "causes";
    if (place?.kind === "processes") return "processes";
    if (place?.kind === "settings") return "settings";
    if (place?.kind === "review") return store.listOf(place.runId);
    return "reviews";
  };
  // In a narrow page, the walkthrough navigator's and the Ask panel's rails join the tabs' (RailSlots).
  const [walkSlot, setWalkSlot] = createSignal<HTMLElement>();
  const [askSlot, setAskSlot] = createSignal<HTMLElement>();
  const merged = () => fit.narrow() && railed();
  const slots: RailSlots = { walk: () => (merged() ? walkSlot() : undefined), ask: () => (merged() ? askSlot() : undefined) };
  return (
    <Show when={store.place()}>
      <RailSlots value={slots}>
      <div class="w-app" data-railed={railed() ? "" : undefined} ref={(element: HTMLDivElement) => fit.observe(element)}>
        <Show
          when={!railed()}
          fallback={
            <div class="w-rails">
              <button type="button" class="w-rail" aria-expanded="false" title="Show the tabs" onClick={() => setUnfolded(true)}>
                <span aria-hidden="true">»</span>
                <span class="w-rail-label">{railWords()}</span>
              </button>
              <Show when={fit.narrow()}>
                <div class="w-rail-slot" ref={setWalkSlot} />
                <div class="w-rail-slot" ref={setAskSlot} />
              </Show>
            </div>
          }
        >
          <Sidebar store={store} tab={tab()} onFold={railable() ? () => setUnfolded(false) : undefined} />
        </Show>
        <main class="w-main">
          <Switch>
            <Match when={store.place()?.kind === "home"}>
              <ReviewsTab store={store} filters={filters} stackPanel={stackPanel} />
            </Match>
            <Match when={store.place()?.kind === "past"}>
              <PastTab store={store} filters={filters} stackPanel={stackPanel} />
            </Match>
            <Match when={store.place()?.kind === "processes"}>
              <ProcessesTab store={store} />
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
                // What the user opened of this pull request before, remembered once wooper-status lists the run.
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
                // A review the agent declined shows why and Review anyway, not a walkthrough or a diff.
                const declined = () => store.state.shown?.run_id === runId && store.state.shown.findings?.status === "skipped";
                const withOverview = () => store.state.review?.run_id === runId && store.state.review.overview !== null && !declined();
                // A finished review's Ask panel and selection bar, which the review's content holds.
                const reviewed = () => store.state.review?.run_id === runId && !declined();
                // One panel at the right at a time: opening the Ask panel closes the stack's, and the
                // stack's folds the Ask panel; a review the user opens from the stack's panel doesn't
                // open its Ask panel on its own over it.
                const ask = createAsk(store, stackPanel.openNow);
                createEffect(ask.open, (open) => {
                  if (open) stackPanel.close(false);
                });
                createEffect(
                  () => stackPanel.shown() !== null,
                  (shows) => {
                    if (shows) ask.close();
                  },
                );
                // The open review's place in its stack, as its list finds it, for the header's Stack chip.
                const stack = () => [store.state.listed, store.state.past].flatMap((list) => list?.reviews ?? []).find((r) => r.run_id === runId)?.stack ?? null;
                let content: HTMLDivElement | undefined;
                let body: HTMLDivElement | undefined;
                const find = createFind();
                // The other of Walkthrough and Diff, which the find bar counts matches in: their text read
                // from the review, only while the bar shows a query (lazy).
                const toDiff = () => mode() === "walkthrough";
                const otherTexts = createMemo(() => {
                  const shown = store.state.review as Review;
                  return toDiff() ? diffTexts(shown) : walkthroughTexts(shown);
                }, { lazy: true });
                const otherView = (): OtherView | null =>
                  withOverview() && (mode() === "walkthrough" || mode() === "diff")
                    ? { name: toDiff() ? "Diff" : "Walkthrough", count: (pattern) => countIn(otherTexts(), pattern), show: () => setMode(toDiff() ? "diff" : "walkthrough") }
                    : null;
                return (
                <FindScope value={find}>
                <ExplainScope value={{ ask: ask.send }}>
                <div class="w-page">
                  <ReviewHeader
                    store={store}
                    back={() => store.open(store.listRoute(runId))}
                    modes={withOverview() ? { mode: mode(), onMode: setMode, views } : undefined}
                    stack={
                      stack()
                        ? {
                            words: `Stack · ${stack()!.position} of ${stack()!.size}`,
                            open: stackPanel.isOpen(store.listOf(runId), stack()!.id),
                            onOpen: (from: HTMLElement) => stackPanel.toggle(store.listOf(runId), stack()!.id, from),
                          }
                        : undefined
                    }
                  />
                  <div class="w-page-body" data-ask={reviewed() ? "" : undefined} ref={(element: HTMLDivElement) => (body = element)}>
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
                            <Match when={declined()}>
                              <NotReviewed store={store} shown={shown()} />
                            </Match>
                            <Match when={withOverview()}>
                              <OverviewReview store={store} memory={memory} views={views} look={look() ?? null} mode={mode()} onMode={setMode} />
                            </Match>
                            <Match when={store.state.review?.run_id === runId}>
                              <ReviewScreen store={store} />
                            </Match>
                            <Match when={shown().outcome === "running"}>
                              <RunningReview shown={shown()} />
                            </Match>
                            <Match when={shown().outcome === "not_reviewed"}>
                              <NothingToReview shown={shown()} />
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
                    <FindBar find={find} root={() => body} other={otherView} />
                  </div>
                </div>
                </ExplainScope>
                </FindScope>
                );
              }}
            </Match>
            <Match when={cause()} keyed>
              {(id: string) => <CausesTab store={store} cause={id} />}
            </Match>
          </Switch>
        </main>
        <Show when={stackPanel.shown()} keyed>
          {(shown: { list: "reviews" | "past"; id: string }) => (
            <StackPanel store={store} panel={stackPanel} filters={filters} list={shown.list} id={shown.id} />
          )}
        </Show>
      </div>
      </RailSlots>
    </Show>
  );
}
