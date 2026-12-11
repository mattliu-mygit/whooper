import { createEffect, createSignal, onCleanup, Show } from "solid-js";
import { Button } from "solid-ditto";
import { createFeedback, FeedbackLine } from "./feedback";
import type { RoundStep } from "./protocol";
import { notRunning, type PageStore } from "./store";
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
 * actions. Prompting Time starts and stops bin/whooper-run, so while whooper-run isn't running, Check
 * now says so with Start, which asks Prompting Time to start it and then checks once it runs.
 * Under the bar, a line says at once what the pressed control does, "Pausing the scheduled rounds…",
 * then what it did or "Failed:" and why. Check now runs a whole round's checking steps now, whatever
 * the hours and a pause: while any round, or a check beside a round's reviews, syncs, fetches, polls,
 * or starts reviews, the button and its line say that step, "Reading Slack…", and once what may start
 * started, its line says what, "2 reviews started, 1 queued until its PR settles", or "Checked while a
 * round runs: 1 review started" for a check beside a round's reviews, which adds only new reviews to
 * that round's queue. It holds no other button, and none holds it but its own call.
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
  /** Whether the call that runs saw the round at a step, after which a round that runs its reviews
   * started what may start. */
  const [stepped, setStepped] = createSignal(false);
  createEffect(stepWords, (words) => {
    if (words && checking.busy()) setStepped(true);
  });
  /** What Check now says while its call runs: the round's step, else its first step until
   * whooper-status reports one, as while a round that runs its reviews takes the ask, or its last once
   * the round started what may start. */
  const [starting, setStarting] = createSignal(false);
  const checkingWords = () => stepWords() ?? (starting() ? "Starting Whooper…" : stepped() ? STEP_WORDS.start : STEP_WORDS.sync);
  // The pending line follows the round's steps as whooper-status reports them.
  createEffect(checkingWords, (words) => checking.progress(words));

  function check() {
    setStepped(false);
    void checking.run(checkingWords(), async () => {
      try {
        return { text: await store.check() };
      } catch (e) {
        if (notRunning(e)) return { text: "Whooper isn't running.", follow: { label: "Start", run: start } };
        throw e;
      }
    });
  }

  /** Start: asks Prompting Time to start whooper-run, then runs Check now once it runs. */
  function start() {
    setStepped(false);
    setStarting(true);
    void checking.run(checkingWords(), async () => {
      try {
        await store.start();
      } finally {
        setStarting(false);
      }
      return { text: await store.checkOnceRunning() };
    });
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
