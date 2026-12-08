import { For, Show } from "solid-js";
import type { Overview, SavedStack } from "../protocol";
import type { PageStore } from "../store";
import { githubOf, reviewOfPr } from "../stacks";

/** The most characters of a GitHub title a box shows when the overview gives the PR no label. */
const SHORT_TITLE = 40;

/** Where a PR of the stack sits against the review's PR, as the legend words it. */
type Kind = "earlier" | "this" | "later";
const KIND_WORDS: Record<Kind, string> = { earlier: "Earlier PRs", this: "This PR", later: "Later PRs" };

type Entry = { pr: number; number: number; title: string; words: string; kind: Kind; note: string | null; area: string | null };

/** A GitHub title cut short for a box: without a prefix such as "feat(shell): ", at most SHORT_TITLE characters. */
export function shortTitle(title: string): string {
  const bare = title.replace(/^[a-z]+(\([^)]*\))?!?:\s*/i, "").trim() || title.trim();
  const words = bare.charAt(0).toUpperCase() + bare.slice(1);
  return words.length > SHORT_TITLE ? `${words.slice(0, SHORT_TITLE - 1).trimEnd()}…` : words;
}

/** The stack's PRs as boxes, bottom first, each with the overview's label or its title cut short;
 * an area only when the overview gives every PR one. Empty when the stack has one PR or lacks pr. */
export function stackEntries(stack: SavedStack, labels: Overview["stack_labels"], pr: number): Entry[] {
  const at = stack.prs.findIndex((p) => p.pr === pr);
  if (at < 0 || stack.prs.length < 2) return [];
  const label = new Map((labels ?? []).map((l) => [l.pr, l]));
  const areas = stack.prs.every((p) => label.get(p.pr)?.area);
  return stack.prs.map((p, i) => ({
    pr: p.pr,
    number: i + 1,
    title: p.title,
    words: label.get(p.pr)?.label ?? shortTitle(p.title),
    kind: i < at ? "earlier" : i === at ? "this" : "later",
    note: p.state !== "open" ? p.state : p.draft ? "draft" : null,
    area: areas ? label.get(p.pr)!.area! : null,
  }));
}

/**
 * The stack map: where the PR sits in its stack, the PRs below it plain, it with a heavy border and
 * "This PR", and the PRs built on it dashed and grey, in one column per area when the overview gives
 * every PR an area, else in one chain. A box opens that PR's newest review when Whooper has one, else
 * the PR on GitHub, and says "not reviewed" when neither Whooper nor the user on GitHub reviewed it;
 * the stack's panel offers Request review for it.
 */
export function StackMap(props: { store: PageStore; entries: Entry[]; repo: string; cut: boolean }) {
  const areas = () => [...new Set(props.entries.flatMap((e) => (e.area ? [e.area] : [])))];
  const open = (pr: number) => {
    const listed = props.store.state.listed;
    const review = listed ? reviewOfPr(listed, props.repo, pr) : undefined;
    if (review) props.store.open(`/reviews/${review.run_id}`);
    else void props.store.openUrl(`https://github.com/${props.repo}/pull/${pr}`).catch(() => undefined);
  };
  /** Whether nobody reviewed pr: Whooper has no review of it, in the lists or before their span, nor
   * one queued, and the user has no review of it on GitHub, so its box says so. */
  const unreviewed = (pr: number) => {
    const listed = props.store.state.listed;
    if (!listed) return false;
    const queued = (listed.requests ?? []).some((p) => p.repo === props.repo && p.pr === pr);
    return !reviewOfPr(listed, props.repo, pr) && !queued && !githubOf(listed, props.repo, pr);
  };
  const Box = (boxProps: { entry: Entry }) => {
    const notes = () => [boxProps.entry.note, boxProps.entry.kind !== "this" && unreviewed(boxProps.entry.pr) ? "not reviewed" : null].filter(Boolean);
    const inside = (
      <>
        <span class="walk-stack-box-ref">
          {boxProps.entry.number} · #{boxProps.entry.pr}
          {notes().map((note) => ` · ${note}`).join("")}
        </span>
        <span class="walk-stack-box-words">{boxProps.entry.words}</span>
        <Show when={boxProps.entry.kind === "this"}>
          <span class="walk-stack-box-this">This PR</span>
        </Show>
      </>
    );
    return (
      <Show
        when={boxProps.entry.kind !== "this"}
        fallback={<div class="walk-stack-box" data-kind="this" aria-current="true" title={boxProps.entry.title}>{inside}</div>}
      >
        <button type="button" class="walk-stack-box" data-kind={boxProps.entry.kind} title={boxProps.entry.title} onClick={() => open(boxProps.entry.pr)}>
          {inside}
        </button>
      </Show>
    );
  };
  return (
    <div class="walk-stack-map">
      <p class="walk-stack-legend">
        <For each={["earlier", "this", "later"] as Kind[]}>{(kind) => <span class="walk-stack-key" data-kind={kind}>{KIND_WORDS[kind]}</span>}</For>
      </p>
      <Show
        when={areas().length > 0}
        fallback={<div class="walk-stack-chain"><For each={props.entries}>{(entry) => <Box entry={entry} />}</For></div>}
      >
        <div class="walk-stack-areas" style={{ "--areas": String(areas().length) }}>
          <For each={areas()}>
            {(area) => (
              <div class="walk-stack-area">
                <p class="walk-stack-area-name">{area}</p>
                <For each={props.entries.filter((entry) => entry.area === area)}>{(entry) => <Box entry={entry} />}</For>
              </div>
            )}
          </For>
        </div>
      </Show>
      <Show when={props.cut}>
        <p class="walk-muted">Whooper read the first 40 PRs of the stack and stopped, so it may have more.</p>
      </Show>
    </div>
  );
}
