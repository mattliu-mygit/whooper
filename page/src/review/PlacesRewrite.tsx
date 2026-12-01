import { createSignal, For, Show } from "solid-js";
import type { PageStore } from "../store";

const message = (error: unknown) => (error instanceof Error ? error.message : String(error));

/** The most of the agent's steps the line shows, newest last. */
const STEPS_SHOWN = 3;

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
  // From the click until whooper rewrite-places's record says it runs.
  const [starting, setStarting] = createSignal(false);
  const [said, setSaid] = createSignal<{ text?: string; failed?: string } | null>(null);
  const running = () => starting() || record()?.status === "rewriting" || record()?.status === "queued";
  const steps = () => (record()?.status === "rewriting" ? (record()?.steps ?? []).slice(-STEPS_SHOWN) : []);
  /** What the record says of a rewrite that ended without rewriting, or with places left as they were. */
  const ended = () => {
    const now = record();
    if (!now) return null;
    if (now.status === "failed") return `Couldn't rewrite the places: ${now.error ?? "the agent gave no answer."}`;
    if (now.status === "stopped") return "Rewrite stopped. The places are as they were.";
    if (now.status === "interrupted") return "The rewrite ended before it finished. The places are as they were.";
    if (now.status === "rewritten" && old() && now.line) return now.line;
    return null;
  };
  async function start() {
    setSaid(null);
    setStarting(true);
    try {
      setSaid({ text: await props.store.rewritePlaces() });
    } catch (e) {
      // whooper rewrite-places saved why in its record, which the review's read shows; a refusal
      // before it saved one says why here.
      setSaid({ failed: message(e) });
    } finally {
      setStarting(false);
    }
  }
  async function stop() {
    try {
      await props.store.stopRewrite();
      // The record says stopped now, before the rewrite's own call returns.
      setStarting(false);
    } catch (e) {
      setSaid({ failed: message(e) });
    }
  }
  const failedWords = () => {
    const failed = said()?.failed;
    // The record's words win over the command's, which name the command.
    return failed && !ended() ? failed.replace(/^whooper-rewrite-places: /, "") : null;
  };
  return (
    <Show when={!props.store.locked() && (old() || running() || said())}>
      <div class="places-rewrite">
        <Show
          when={running()}
          fallback={
            <>
              <Show when={old()}>
                <button type="button" class="walk-link places-rewrite-start" onClick={() => void start()}>
                  Rewrite in plain words
                </button>
              </Show>
              <Show when={said()?.text && !ended()}>
                <p class="places-rewrite-line" role="status">{said()!.text}</p>
              </Show>
              <Show when={ended()}>{(words) => <p class="places-rewrite-line" role="status">{words()}</p>}</Show>
              <Show when={failedWords()}>{(words) => <p class="places-rewrite-line w-error-lines" role="alert">Couldn't rewrite the places: {words()}</p>}</Show>
            </>
          }
        >
          <div class="places-rewrite-line" role="status" aria-busy="true">
            <span>{record()?.status === "queued" ? "Waiting to rewrite in plain words…" : "Rewriting in plain words…"}</span>
            <button type="button" class="walk-link" onClick={() => void stop()}>
              Stop
            </button>
          </div>
          <Show when={steps().length > 0}>
            <ul class="places-rewrite-steps" aria-label="What the agent did so far">
              <For each={steps()}>{(step) => <li>{step}</li>}</For>
            </ul>
          </Show>
        </Show>
      </div>
    </Show>
  );
}
