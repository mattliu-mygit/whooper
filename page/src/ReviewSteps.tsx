import { createEffect, createSignal, For, onCleanup, Show, untrack } from "solid-js";
import { ChevronDownIcon, ChevronRightIcon, StatusDot, type Status } from "solid-ditto";
import type { ActivityStep, Shown } from "./protocol";
import type { PageStore } from "./store";
import { PROGRESS_TICK_MS, spanWords } from "./text";

/** Each status's dot and the words it says. */
const DOTS: Record<ActivityStep["status"], [Status, string]> = {
  running: ["running", "Running"],
  done: ["success", "Done"],
  failed: ["error", "Failed"],
  skipped: ["idle", "Skipped"],
};

/** A line's time, "3:42:07 PM". */
const timeOf = (at: number | null) => (at === null ? "" : new Date(at * 1000).toLocaleTimeString([], { hour: "numeric", minute: "2-digit", second: "2-digit" }));

/**
 * A running or failed review's steps, as a CI job's log lists them (activity.jsonl): each step a row,
 * "Test gaps · 1 min · 12 of 40 changed lines untested", with its status's dot and a running step's
 * time counting on, which opens its lines in a box that keeps to the newest line unless the user
 * scrolled up; Setup's lines are the end of setup.log. The running step and a failed one open by
 * themselves, and a step
 * the user opened or closed stays so while the page reads the steps again: the rows are keyed by the
 * step's name, so a read keeps them and their boxes, scrolled where they were.
 */
export function ReviewSteps(props: { shown: Shown }) {
  const [chosen, setChosen] = createSignal<Record<string, boolean>>({});
  const [clock, setClock] = createSignal(Date.now());
  const ticking = setInterval(() => setClock(Date.now()), PROGRESS_TICK_MS);
  onCleanup(() => clearInterval(ticking));
  const steps = () => props.shown.activity ?? [];
  return (
    <Show when={steps().length > 0}>
      <ol class="w-steps" aria-label="Steps">
        <For each={steps()} keyed={(s: ActivityStep) => s.step}>
          {(step) => {
            // A row is keyed by its step's name, which never changes.
            const name = untrack(() => step().step);
            const open = () => chosen()[name] ?? (step().status === "running" || step().status === "failed");
            const lines = () =>
              name === "setup" && props.shown.setup_tail
                ? props.shown.setup_tail.split("\n").map((line) => ({ at: null, line }))
                : step().lines;
            const span = () => {
              const s = step();
              return s.started_at === null ? null : spanWords(((s.ended_at ?? clock() / 1000) - s.started_at) * 1000);
            };
            const words = () => [step().label, span(), step().summary].filter(Boolean).join(" · ");
            const id = `w-step-${name}`;
            // Whether the box shows its newest line, which new lines then keep it at.
            let stuck = true;
            let box: HTMLPreElement | undefined;
            createEffect(
              () => [lines().length, open()],
              () => {
                if (stuck && box) box.scrollTop = box.scrollHeight;
              },
            );
            return (
              <li class="w-step" data-status={step().status}>
                <button type="button" class="w-step-row" aria-expanded={open() ? "true" : "false"} aria-controls={id} onClick={() => setChosen((now) => ({ ...now, [name]: !open() }))}>
                  {open() ? <ChevronDownIcon /> : <ChevronRightIcon />}
                  <StatusDot status={DOTS[step().status][0]} label={DOTS[step().status][1]} />
                  <span>{words()}</span>
                </button>
                <pre
                  class="w-log w-step-log"
                  id={id}
                  tabindex="0"
                  hidden={!open()}
                  ref={box}
                  onScroll={(event) => {
                    const at = event.currentTarget;
                    stuck = at.scrollTop + at.clientHeight >= at.scrollHeight - 4;
                  }}
                >
                  <Show when={lines().length > 0} fallback={<span class="w-hint">No lines yet.</span>}>
                    <For each={lines()}>
                      {(entry) => (
                        <>
                          <Show when={entry.at !== null}>
                            <span class="w-step-time">{timeOf(entry.at)} </span>
                          </Show>
                          {entry.line}
                          {"\n"}
                        </>
                      )}
                    </For>
                  </Show>
                </pre>
              </li>
            );
          }}
        </For>
      </ol>
    </Show>
  );
}

/**
 * A review's Steps view, beside its Walkthrough and Diff: how it ran, its steps as ReviewSteps lists
 * them, read only as the view opens and again as they change while it shows, as for a review whose
 * fixes or teardown still run. A review from before activity.jsonl has none.
 */
export function StepsView(props: { store: PageStore; shown: Shown }) {
  onCleanup(props.store.watchSteps(untrack(() => props.shown.run_id)));
  return (
    <section class="w-column" aria-label="How the review ran">
      <Show when={props.shown.activity} fallback={<p class="w-hint" role="status">Reading the steps…</p>}>
        {(steps) => (
          <Show when={steps().length > 0} fallback={<p class="w-hint">This review ran before Whooper kept its steps.</p>}>
            <ReviewSteps shown={props.shown} />
          </Show>
        )}
      </Show>
    </section>
  );
}
