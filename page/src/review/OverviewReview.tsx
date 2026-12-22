import { createEffect, createSignal, Match, onCleanup, Show, snapshot, Switch, untrack } from "solid-js";
import type { Overview, Review } from "../protocol";
import { ReviewScreen, type DiffLines } from "../Review";
import { StepsView } from "../ReviewSteps";
import type { SinceTarget } from "../SinceImpact";
import type { PageStore } from "../store";
import { ExplainScope } from "./CodeExplain";
import { ConnectionsView } from "./Connections";
import { diffReturn, setDiffReturn } from "./answerDrafts";
import { CaptureView } from "./Capture";
import { ExamplesView } from "./Examples";
import type { LastLook, ReviewMemory } from "./memory";
import { ReviewTop } from "./ReviewTop";
import { TestGapsView } from "./TestGaps";
import { viewHasData, type FullViewId, type ReviewViews } from "./views";
import { Walkthrough, type WalkSpot } from "./Walkthrough";

/** What a review with an overview shows: its walkthrough, its diff, how it ran (its steps), or a view in full in the walkthrough's place, such as the map of how the changed code connects. */
export type ReviewMode = "walkthrough" | "diff" | "steps" | FullViewId;

/**
 * A finished review that wrote an overview: it opens on its walkthrough, headed by the verdict banner
 * and the since notice, which head its Diff too. A view's summary in the walkthrough opens the view
 * in full in its place, which keeps the walkthrough as it was to come back to; turning that view off,
 * or a new read without its data, goes back to the walkthrough. Walkthrough | Diff | Steps and the
 * Views menu sit in the review's header.
 */
export function OverviewReview(props: {
  store: PageStore;
  memory: ReviewMemory;
  views: ReviewViews;
  look: LastLook | null;
  mode: ReviewMode;
  onMode(mode: ReviewMode): void;
}) {
  const store = props.store;
  const review = () => store.state.review as Review & { overview: Overview };
  /** The view that shows in full in the walkthrough's place, while it is on and the review has its data. */
  const full = (): FullViewId | null => {
    const mode = props.mode;
    return mode !== "walkthrough" && mode !== "diff" && mode !== "steps" && props.views.isOn(mode) && viewHasData(mode, review()) ? mode : null;
  };
  createEffect(
    () => props.mode !== "walkthrough" && props.mode !== "diff" && props.mode !== "steps" && full() === null,
    (gone) => {
      if (gone) untrack(() => props.onMode("walkthrough"));
    },
  );
  const removed = () => !store.earlier() && store.entry()?.removed_by_user === true;
  // What a count of the new-commits line asked to show, which the walkthrough shows, opening first
  // in place of the Diff or a view in full.
  const [jump, setJump] = createSignal<SinceTarget | null>(null);
  const onJump = (target: SinceTarget) => {
    if (props.mode !== "walkthrough") props.onMode("walkthrough");
    setJump({ ...target });
  };
  const top = () => <ReviewTop store={store} memory={props.memory} views={props.views} look={props.look} onJump={onJump} />;
  const back = () => props.onMode("walkthrough");
  // The lines Open in Diff asked for, which the Diff takes as it opens, so the Diff opened later from
  // the header opens where it would anyway.
  let openAt: DiffLines | null = null;
  const openInDiff = (lines: DiffLines) => {
    openAt = lines;
    props.onMode("diff");
  };
  // Where the walkthrough was when a draft's Show in diff opened the Diff from it, which the walkthrough
  // opens at when it shows again, by Back to walkthrough or the header; and the walkthrough's reader of it.
  let spot: WalkSpot | null = null;
  let readSpot: (() => WalkSpot) | null = null;
  const takeSpot = () => {
    const kept = spot;
    spot = null;
    return kept;
  };
  // PROTOTYPE (answerDrafts.tsx): Show in diff, under a draft from an Ask answer whose line no layer
  // shows, opens the Diff at it, keeping where the walkthrough was for Back to walkthrough.
  const draftInDiff = (lines: DiffLines) => {
    spot = readSpot?.() ?? null;
    setDiffReturn({ store, back });
    openInDiff(lines);
  };
  const dropReturn = () => {
    if (untrack(diffReturn)?.store === store) setDiffReturn(null);
  };
  createEffect(
    () => props.mode,
    (mode) => {
      if (mode !== "diff") dropReturn();
    },
  );
  onCleanup(dropReturn);
  const takeOpenAt = () => {
    const lines = openAt;
    openAt = null;
    return lines;
  };
  return (
    <Switch>
      <Match when={props.mode === "steps" && store.state.shown}>{(shown) => <StepsView store={store} shown={shown()} />}</Match>
      <Match when={props.mode === "diff"}>
        <ReviewScreen store={store} top={top()} openAt={takeOpenAt()} />
      </Match>
      <Match when={true}>
        <div class="review-screen">
          <ExplainScope value={{ open: openInDiff }}>
            <Walkthrough
              store={store}
              memory={props.memory}
              views={props.views}
              top={top()}
              active={full() === null}
              canDecide={!store.locked() && !removed() && !store.isLocal()}
              onShowDiff={() => props.onMode("diff")}
              onOpenInDiff={openInDiff}
              onDraftInDiff={draftInDiff}
              onOpenView={(id) => props.onMode(id)}
              resume={takeSpot()}
              keepSpot={(read) => (readSpot = read)}
              jump={jump()}
              onJumped={() => setJump(null)}
            />
          </ExplainScope>
          <Switch>
            {/* Plain copies of the store's data, which the views read in keyed lists and the diff's callbacks. */}
            <Match when={full() === "connections" && review().connections}>
              {(connections) => <ConnectionsView connections={snapshot(connections())} patch={review().patch} onBack={back} />}
            </Match>
            <Match when={full() === "test-gaps" && review().test_gaps}>
              {(testGaps) => <TestGapsView testGaps={snapshot(testGaps())} patch={review().patch} onBack={back} />}
            </Match>
            <Match when={full() === "inputs" && review().examples}>
              {(examples) => <ExamplesView examples={snapshot(examples())} onBack={back} />}
            </Match>
            <Match when={full() === "capture" && review().captures}>
              {(captures) => <CaptureView store={store} captures={snapshot(captures())} onBack={back} />}
            </Match>
          </Switch>
        </div>
      </Match>
    </Switch>
  );
}
