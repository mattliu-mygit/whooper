import { Show } from "solid-js";
import type { PageStore } from "../store";
import { AgentJob } from "./AgentJob";

/**
 * The top of Places to look for a review whose places are from before each said what the code is
 * for, what the PR changes, what could go wrong, and what to check: a quiet Rewrite in plain words,
 * which runs whooper rewrite-places. While it runs, the line says so with the agent's last few steps,
 * such as "Reading places.patch", and Stop; once it ends, the places above show their new words as the
 * review is read again, and the line says what it did, or why it failed or stopped. A submitted or
 * superseded review offers no rewrite.
 */
export function PlacesRewrite(props: { store: PageStore }) {
  const review = () => props.store.state.review;
  const record = () => review()?.places_rewrite ?? null;
  const old = () => (review()?.overview?.places ?? []).some((place) => place.does === undefined);
  return (
    <Show when={!props.store.locked()}>
      <AgentJob
      class="places-rewrite"
      record={record()}
      working="rewriting"
      offer={old()}
      startLabel="Rewrite in plain words"
      workingText="Rewriting in plain words…"
      queuedText="Waiting to rewrite in plain words…"
      failedText="Couldn't rewrite the places"
      stoppedText="Rewrite stopped. The places are as they were."
      interruptedText="The rewrite ended before it finished. The places are as they were."
      doneLine={() => (record()?.status === "rewritten" && old() ? (record()?.line ?? null) : null)}
      tag="whooper-rewrite-places"
      start={props.store.rewritePlaces}
      stop={props.store.stopRewrite}
      />
    </Show>
  );
}
