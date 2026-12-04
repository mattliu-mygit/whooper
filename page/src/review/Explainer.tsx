import { For, Show } from "solid-js";
import type { Explainer } from "../protocol";
import type { PageStore } from "../store";
import { GlossaryProvider, Inline, TITLE } from "../text";
import { AgentJob } from "./AgentJob";

/** No glossary inside What this PR does, whose terms its own list defines just below them. */
const NO_TERMS = () => [];

/**
 * What this PR does, which opens the walkthrough: what changes for a user or caller once the PR
 * merges, why anyone needs it, where it fits, and the PR's terms, each with a one-line definition.
 * Elsewhere in the walkthrough, the first use of each term in a paragraph shows its definition when
 * clicked (Inline).
 */
export function ExplainerBody(props: { explainer: Explainer }) {
  const glossary = () => props.explainer.glossary ?? [];
  return (
    <GlossaryProvider value={NO_TERMS}>
      <p class="walk-explainer-what"><Inline text={props.explainer.what} /></p>
      <Show when={props.explainer.why}>{(why) => <p><span class="walk-eyebrow">Why</span> <Inline text={why()} /></p>}</Show>
      <Show when={props.explainer.how_it_fits}>{(fits) => <p><span class="walk-eyebrow">Where it fits</span> <Inline text={fits()} /></p>}</Show>
      <Show when={glossary().length > 0}>
        <dl class="walk-glossary" aria-label="Terms">
          <For each={glossary()}>
            {(entry) => (
              <div>
                <dt>{entry.term}</dt>
                <dd><Inline text={entry.definition} /></dd>
              </div>
            )}
          </For>
        </dl>
      </Show>
    </GlossaryProvider>
  );
}

/**
 * Explain this PR, in What this PR does of a review whose overview has no explainer, such as one from
 * before reviews wrote it: runs whooper explain, which reads the review's record and the PR's head
 * with the agent that rewrites places, in about a minute. While it runs, the line says so with the
 * agent's last steps and Stop; once it ends, the section shows the explainer as the review is read
 * again, or the line says why it failed or stopped.
 */
export function ExplainRun(props: { store: PageStore; missing: boolean }) {
  const record = () => props.store.state.review?.explain ?? null;
  return (
    <AgentJob
      class="explain-run"
      record={record()}
      working="explaining"
      offer={props.missing}
      startLabel="Explain this PR"
      workingText="Explaining this PR in plain words…"
      queuedText="Waiting to explain this PR…"
      failedText="Couldn't explain the PR"
      stoppedText="Stopped. The walkthrough is as it was."
      interruptedText="The explanation ended before it finished. The walkthrough is as it was."
      tag="whooper-explain"
      start={props.store.explain}
      stop={props.store.stopExplain}
    />
  );
}

/** What What this PR does says of a review without an explainer, above Explain this PR. */
export const NO_EXPLAINER = `${TITLE}'s review didn't explain this PR in plain words.`;
