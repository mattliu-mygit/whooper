import { For, Show } from "solid-js";
import type { OverviewProblem } from "../protocol";
import { plural, TITLE } from "../text";

/** "a", "a and b", "a, b, and c". */
function listed(words: string[]): string {
  if (words.length <= 2) return words.join(" and ");
  return `${words.slice(0, -1).join(", ")}, and ${words.at(-1)}`;
}

/**
 * The one line that says what Whooper left out or trimmed of the overview the review wrote: for one
 * part, the part and why, as "Whooper trimmed 1 place: its lines 82–98 span 2 changes in the diff
 * (60–88 and 92–98), so the walkthrough shows 82–88."; for more, how many of each kind, as "Whooper
 * left out 7 layer ranges and 1 layer.".
 */
export function problemsLine(problems: OverviewProblem[]): string {
  if (problems.length === 1) {
    const [only] = problems;
    return `${TITLE} ${only.action} 1 ${only.item}: ${only.reason}.`;
  }
  const counts = new Map<string, { action: string; item: string; count: number }>();
  for (const p of problems) {
    const key = `${p.action}\n${p.item}`;
    const entry = counts.get(key) ?? { action: p.action, item: p.item, count: 0 };
    entry.count += 1;
    counts.set(key, entry);
  }
  return `${TITLE} ${listed([...counts.values()].map((c) => `${c.action} ${plural(c.count, c.item)}`))}.`;
}

/** One part Whooper left out or trimmed, with why: "Place “Existing callers”: its lines … Whooper trimmed it." */
function problemText(p: OverviewProblem): string {
  const named = `${p.item[0].toUpperCase()}${p.item.slice(1)}${p.title ? ` “${p.title}”` : ""}`;
  // "left out" puts its "it" before the "out": "Whooper left it out."
  const did = p.action === "left out" ? "left it out" : `${p.action} it`;
  return `${named}: ${p.reason}. ${TITLE} ${did}.`;
}

/**
 * A quiet line under the walkthrough's verdict when Whooper left out or trimmed part of the
 * overview, as a place whose lines span two changes of the diff, or skipped a candidate the review
 * left out that broke the schema; a click opens each part with why. Nothing when Whooper kept every
 * part.
 */
export function OverviewProblems(props: { problems: OverviewProblem[] }) {
  return (
    <Show when={props.problems.length > 0}>
      <details class="walk-problems">
        <summary>{problemsLine(props.problems)}</summary>
        <ul>
          <For each={props.problems}>{(p) => <li>{problemText(p)}</li>}</For>
        </ul>
      </details>
    </Show>
  );
}
