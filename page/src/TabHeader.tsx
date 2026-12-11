import { createEffect, createSignal, onCleanup, Show } from "solid-js";
import { Button } from "solid-ditto";
import { createFeedback, FeedbackLine } from "./feedback";
import type { RoundStep } from "./protocol";
import type { PageStore } from "./store";
import { ago } from "./text";

/** What Check now says while the round is at each step, as whooper check says it. */
const STEP_WORDS: Record<Exclude<RoundStep, "reviews">, string> = {
  sync: "Checking GitHub…",
  fetch: "Fetching requests…",
  poll: "Reading Slack…",
  start: "Starting reviews…",
};

/**
 * The header of one of the page's tabs: its title, one line about it, and Whooper's own controls:
 * when the last sync ran, Pause or Resume, and Check now, the manifest's pause, resume, and check
 * actions. Start and Stop stay in Prompting Time, which starts and stops bin/whooper-run; no action of
 * Whooper's does either. Under the bar, a line says at once what the pressed control does, "Pausing
 * the scheduled rounds…", then what it did or "Failed:" and why. Check now runs a whole round now,
 * whatever the hours and a pause: while any round syncs, fetches, polls, or starts reviews, the button
 * and its line say that step, "Reading Slack…", and once the round started what may start, its line
 * says what, "2 reviews started, 1 queued until its PR settles"; while a round already runs, whooper
 * check starts no other and says so. It holds no other button, and none holds it but its own call.
 */
export function TabHeader(props: { store: PageStore; title: string; words: string }) {
  const store = props.store;
  const pausing = createFeedback();
  const checking = createFeedback();
  // "Synced 3 min ago" counts on as the page stays open.
  const [now, setNow] = createSignal(new Date());
  const timer = setInterval(() => setNow(new Date()), 30_000);
  onCleanup(() => clearInterval(timer));
  const paused = () => store.state.status?.paused === true;

  function pauseOrResume() {
    if (store.heldNow()) return;
    if (paused()) void pausing.run("Resuming the scheduled rounds…", async () => (await store.resume(), { text: "Resumed the scheduled rounds." }));
    else void pausing.run("Pausing the scheduled rounds…", async () => (await store.pause(), { text: "Paused the scheduled rounds." }));
  }

  /** The words of the step the running round is at, or null while none runs or it runs its reviews. */
  const stepWords = () => {
    const step = store.roundStep();
    return step && step !== "reviews" ? STEP_WORDS[step] : null;
  };
  /** What Check now says while its call runs: the round's step, else its first step until
   * whooper-status reports the round, or its last once the round runs its reviews. */
  const checkingWords = () => stepWords() ?? (store.roundStep() === "reviews" ? STEP_WORDS.start : STEP_WORDS.sync);
  // The pending line follows the round's steps as whooper-status reports them.
  createEffect(checkingWords, (words) => checking.progress(words));

  function check() {
    void checking.run(checkingWords(), async () => ({ text: await store.check() }));
  }

  /** When the last sync ran, or null for an older Whooper, whose status has no sync. */
  const lastSync = () => {
    const sync = store.state.status?.sync;
    if (!sync) return null;
    if (!sync.last) return "Not synced yet";
    return `${sync.last.result === "failed" ? "Sync failed" : "Synced"} ${ago(sync.last.ended_at, now())}`;
  };

  return (
    <header class="w-tab-header">
      <div class="w-tab-header-bar">
        <h1 id="tab-title">{props.title}</h1>
        <span class="w-tab-words">{props.words}</span>
        <span class="w-spacer" />
        <Show when={lastSync()}>{(line) => <span class="w-tab-words w-sync-line">{line()}</span>}</Show>
        <Button
          disabled={store.held() || pausing.pending() || store.state.status === null}
          onClick={pauseOrResume}
        >
          {paused() ? "Resume" : "Pause"}
        </Button>
        <Button variant="primary" disabled={checking.pending()} onClick={check}>
          {checking.pending() ? checkingWords() : (stepWords() ?? "Check now")}
        </Button>
      </div>
      <FeedbackLine feedback={pausing} held={false} />
      <FeedbackLine feedback={checking} held={false} />
    </header>
  );
}
