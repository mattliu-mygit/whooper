import { createSignal, onCleanup, Show } from "solid-js";

/** How long an action's call runs before its pending line adds "still working". */
export const SLOW_MS = 10_000;

/** What an action's call did, as its line says it: what worked, with a follow-up such as Undo or Poll
 * now, and what failed and why, either or both. */
export interface Said {
  text?: string;
  follow?: { label: string; run: () => void };
  failed?: string;
}

/** What an action's line says: its pending words while the call runs, then what it did. */
export type Line = { pending: string; slow: boolean } | Said;

export const message = (error: unknown) => (error instanceof Error ? error.message : String(error));

/**
 * The line that says an action was pressed and then what it did: `run` shows its pending words the
 * moment the click lands, "Queuing 4 reruns…", adds "still working" once the call runs SLOW_MS, and
 * replaces them with what the call did or why it failed. While one runs, `run` refuses another, read
 * from a plain variable rather than the line, since Solid draws the line only at its next flush and a
 * second click can land before that.
 */
export function createFeedback() {
  const [line, setLine] = createSignal<Line | null>(null);
  let running = false;
  let words = "";
  let slow: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => clearTimeout(slow));
  return {
    line,
    /** Whether a call runs, for the controls that start one. */
    pending: () => {
      const current = line();
      return current !== null && "pending" in current;
    },
    /** Whether a call runs, read at once, for a click handler. */
    busy: () => running,
    clear: () => setLine(null),
    /** Replaces the pending words of the call that runs, such as with how far it got, keeping its
     * "still working"; does nothing when no call runs. */
    progress(pending: string) {
      if (!running) return;
      words = pending;
      const now = line();
      setLine({ pending, slow: now !== null && "pending" in now && now.slow });
    },
    /** Shows pending, runs work, and shows what it says or why it threw; false, running nothing, while
     * another call runs. */
    async run(pending: string, work: () => Promise<Said>): Promise<boolean> {
      if (running) return false;
      running = true;
      words = pending;
      setLine({ pending, slow: false });
      slow = setTimeout(() => setLine({ pending: words, slow: true }), SLOW_MS);
      let said: Said;
      try {
        said = await work();
      } catch (e) {
        said = { failed: message(e) };
      }
      clearTimeout(slow);
      running = false;
      setLine(said.text || said.failed ? said : null);
      return true;
    },
  };
}

export type Feedback = ReturnType<typeof createFeedback>;

/** A feedback's line: the pending words, or what the call did with its follow-up, and under it
 * "Failed:" in red and why, one review per line after a call on several. `held` disables the follow-up. */
export function FeedbackLine(props: { feedback: Feedback; held: boolean }) {
  return <LineView line={props.feedback.line()} held={props.held} />;
}

/** A line as FeedbackLine shows it, for a line that something other than a feedback keeps, such as
 * the store's word on an approval, which outlives the review it came from. */
export function LineView(props: { line: Line | null; held: boolean }) {
  const pending = () => {
    const now = props.line;
    return now && "pending" in now ? now : null;
  };
  const said = () => {
    const now = props.line;
    return now && !("pending" in now) ? now : null;
  };
  return (
    <>
      <Show when={pending()}>
        {(now) => (
          <div class="w-notice" role="status" aria-busy="true">
            <span>{now().slow ? `${now().pending} still working` : now().pending}</span>
          </div>
        )}
      </Show>
      <Show when={said()?.text}>
        {(text) => (
          <div class="w-notice" role="status">
            <span>{text()}</span>
            <Show when={said()?.follow}>
              {(follow) => (
                <button type="button" class="w-link" disabled={props.held} onClick={() => follow().run()}>
                  {follow().label}
                </button>
              )}
            </Show>
          </div>
        )}
      </Show>
      <Show when={said()?.failed}>
        {(failed) => (
          <p class="w-failed-line w-error-lines" role="alert">
            <strong class="w-failed">Failed:</strong> {failed()}
          </p>
        )}
      </Show>
    </>
  );
}
