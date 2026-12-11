import { For, Show } from "solid-js";
import { Button } from "solid-ditto";
import type { Review, SessionsRecord, SessionSummary } from "../protocol";
import type { PageStore } from "../store";

/** Why Whooper shows the session it picked: the one that said look first, or else the one with the most comments. */
function pickedWhy(record: SessionsRecord): string {
  const picked = record.sessions.find((s) => s.n === record.shown);
  const split = record.sessions.some((s) => s.verdict === "look_first") && record.sessions.some((s) => s.verdict === "approve_once_ci_passes");
  return split && picked?.verdict === "look_first" ? "it said look first" : "it found the most comments";
}

/** What a session's button can't show, when it can't: a failed session, or one without an overview. */
function missing(session: SessionSummary, shown: number): string | null {
  if (session.status === "failed") return "failed";
  if (session.n !== shown && !session.overview) return "no walkthrough";
  return null;
}

/**
 * Under the verdict of a review with several sessions of its agent: which session's walkthrough,
 * places, and examples the review shows, and one button per session that switches to its own. The
 * comments stay the merged ones whichever session shows, each saying which sessions found it. A failed
 * session says why on its own line.
 */
export function SessionSwitch(props: { store: PageStore; review: Review }) {
  const record = () => props.review.sessions!;
  const current = () => props.review.session ?? record().shown;
  const line = () =>
    current() === record().shown
      ? `Walkthrough and examples from session ${current()} of ${record().count}, picked as ${pickedWhy(record())}.`
      : `Walkthrough and examples from session ${current()} of ${record().count}. Whooper picked session ${record().shown}.`;
  const failed = () => record().sessions.filter((s) => s.status === "failed");
  return (
    <section class="session-switch" aria-label="Sessions">
      <p class="session-switch-line">
        <span>{line()}</span>
        <For each={record().sessions}>
          {(session) => (
            <Button
              aria-pressed={session.n === current() ? "true" : "false"}
              disabled={missing(session, record().shown) !== null}
              onClick={() => props.store.showSession(session.n)}
            >
              {`Session ${session.n}`}
              <Show when={missing(session, record().shown)}>{(why) => ` · ${why()}`}</Show>
            </Button>
          )}
        </For>
      </p>
      <For each={failed()}>{(session) => <p class="session-switch-failed">{`Session ${session.n} failed: ${session.failure ?? "no reason given"}`}</p>}</For>
    </section>
  );
}
