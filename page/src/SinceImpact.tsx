import { createSignal, For, onCleanup, Show } from "solid-js";
import { Button } from "solid-ditto";
import type { Review, SinceImpact } from "./protocol";
import type { PageStore } from "./store";
import { plural, shortDate } from "./text";

/** What a count in the new-commits line jumps to: a place to look, a draft comment, or a layer. */
export type SinceTarget = { kind: "place" | "draft" | "layer"; id: string };

/** One count of the new-commits line: its words, the words around them, and the IDs it jumps through. */
type Count = { kind: SinceTarget["kind"]; before: string; words: string; ids: string[] };

/** How long after the page's check of the PR's head the line says "checked just now". */
const JUST_NOW_MS = 60_000;

/** Whether the commits since the review change the lines of part `id`, a place, a layer, or a draft
 * comment, by whooper show's since_impact. */
export function changedSince(review: Pick<Review, "since_impact"> | null, kind: "places" | "layers" | "drafts", id: string): boolean {
  return review?.since_impact?.[kind].changed.includes(id) ?? false;
}

/**
 * What the new-commits line counts: the places the commits change, the lines of the draft comments the
 * review includes and of those it leaves out, apart, by the drafts as they are now, and the layers whose
 * files they change; each with the IDs it jumps through. A kind with nothing changed is left out.
 */
export function sinceCounts(impact: SinceImpact, review: Review): { drafts: Count[]; layers: Count | null } {
  const included = (id: string) => review.drafts.findings[id]?.included ?? false;
  const counts: Count[] = [];
  const places = impact.places;
  if (places.changed.length > 0) counts.push({ kind: "place", before: "", words: `${places.changed.length} of ${plural(places.ids.length, "place")}`, ids: places.changed });
  for (const [keep, word] of [
    [included, "included comment"],
    [(id: string) => !included(id), "left-out comment"],
  ] as const) {
    const all = impact.drafts.ids.filter(keep);
    const hit = impact.drafts.changed.filter(keep);
    if (hit.length > 0) counts.push({ kind: "draft", before: "the lines of ", words: `${hit.length} of ${plural(all.length, word)}`, ids: hit });
  }
  const layers = impact.layers;
  return {
    drafts: counts,
    layers: layers.changed.length > 0 ? { kind: "layer", before: "files in ", words: `${layers.changed.length} of ${plural(layers.ids.length, "layer")}`, ids: layers.changed } : null,
  };
}

/** A draft comment's card, scrolled to and focused, wherever the review draws it; for a review
 * without a walkthrough, whose drafts all show in its Diff. */
function showDraft(id: string) {
  const card = document.querySelector<HTMLElement>(`[data-draft-id="${CSS.escape(id)}"]`);
  card?.scrollIntoView?.({ block: "center" });
  card?.focus({ preventScroll: true });
}

/** "changed since review", beside a place or a draft comment whose lines the commits since the review change. */
export function ChangedTag() {
  return (
    <span class="w-since-tag" title="The commits since this review change these lines">
      changed since review
    </span>
  );
}

/**
 * The line under "New commits since this review" that says what those commits change of the review,
 * so you can tell whether it still applies: "The new commits change 2 of 4 places, the lines of 3 of 5
 * included comments, and files in 1 of 2 layers.", or "None of your drafts' lines or places changed ·
 * this review likely still applies." Each count is a button that jumps to the next place, draft
 * comment, or layer it counts, through onJump, or for a draft comment without it, to its card. When
 * the reviewed change could not be replayed onto the PR's new base, it says the counts may hold the
 * base branch's changes. After the page's own check of the PR's head it says "checked just now", and
 * after a minute when it checked. Rerun review, given rerun, runs the header's rerun.
 */
export function SinceImpactLine(props: {
  store: PageStore;
  review: Review;
  impact: SinceImpact;
  onJump?: (target: SinceTarget) => void;
  rerun?: { disabled: boolean; onClick(): void };
}) {
  const [now, setNow] = createSignal(Date.now());
  const tick = setInterval(() => setNow(Date.now()), 10_000);
  onCleanup(() => clearInterval(tick));
  const counts = () => sinceCounts(props.impact, props.review);
  const all = () => [...counts().drafts, ...(counts().layers ? [counts().layers!] : [])];
  // Each count's next ID, so pressing it again goes on to the next part it counts.
  const next = new Map<string, number>();
  const jump = (count: Count) => {
    const key = `${count.kind}:${count.before}${count.words}`;
    const at = (next.get(key) ?? 0) % count.ids.length;
    next.set(key, at + 1);
    const target = { kind: count.kind, id: count.ids[at] };
    if (props.onJump) props.onJump(target);
    else if (target.kind === "draft") showDraft(target.id);
  };
  const button = (count: Count) => (
    <>
      {count.before}
      <button type="button" class="w-link w-since-count" onClick={() => jump(count)} title={`Show the ${count.kind === "draft" ? "draft comment" : count.kind} the new commits change`}>
        {count.words}
      </button>
    </>
  );
  const checked = () => {
    const at = props.store.headCheckedAt(props.review.run_id);
    if (at === null) return null;
    return now() - at < JUST_NOW_MS ? "checked just now" : `checked ${shortDate(new Date(at).toISOString())}`;
  };
  return (
    <p class="w-since-impact" data-since-impact={counts().drafts.length > 0 ? "changed" : "none"}>
      <Show
        when={counts().drafts.length > 0}
        fallback={
          <span>
            None of your drafts' lines or places changed
            <Show when={counts().layers}>{(layers) => <>, only {button(layers())}</>}</Show> · this review likely still applies.
          </span>
        }
      >
        <span>
          The new commits change{" "}
          <For each={all()}>
            {(count, i) => (
              <>
                {i() > 0 ? (i() === all().length - 1 ? (all().length > 2 ? ", and " : " and ") : ", ") : ""}
                {button(count)}
              </>
            )}
          </For>
          .
        </span>
      </Show>
      <Show when={props.impact.base === "base_changes"}>
        <span class="w-hint"> The counts may include the base branch's changes, as the reviewed change does not replay cleanly onto the new base.</span>
      </Show>
      <Show when={props.impact.base === "resolved" && props.impact.resolved}>
        {(resolved) => (
          <span class="w-hint">
            {" "}
            In {resolved().files.join(", ")}, the counts may include the base branch's changes, as the base edited the same lines as the
            reviewed change.
          </span>
        )}
      </Show>
      <Show when={checked()}>{(words) => <span class="w-hint"> · {words()}</span>}</Show>
      <Show when={props.rerun}>
        {(rerun) => (
          <Button class="w-since-rerun" variant="primary" disabled={rerun().disabled} onClick={() => rerun().onClick()}>
            Rerun review
          </Button>
        )}
      </Show>
    </p>
  );
}
