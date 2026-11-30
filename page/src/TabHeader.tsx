import { Button } from "@prompting-time/ui";
import { createFeedback, FeedbackLine } from "./feedback";
import type { PageStore } from "./store";

/**
 * The header of one of the page's tabs: its title, one line about it, and Whooper's own controls,
 * Pause or Resume and Poll now, the manifest's pause, resume, and round actions. Start and Stop stay
 * in Prompting Time, which starts and stops bin/whooper-run; no action of Whooper's does either.
 * Under the bar, a line says at once what the pressed control does, "Pausing the scheduled rounds…",
 * then what it did or "Failed:" and why. Poll now says Polling… while a round runs, which can take
 * minutes, has its own line, and holds no other button.
 */
export function TabHeader(props: { store: PageStore; title: string; words: string }) {
  const store = props.store;
  const pausing = createFeedback();
  const polling = createFeedback();
  const paused = () => store.state.status?.paused === true;

  function pauseOrResume() {
    if (store.heldNow()) return;
    if (paused()) void pausing.run("Resuming the scheduled rounds…", async () => (await store.resume(), { text: "Resumed the scheduled rounds." }));
    else void pausing.run("Pausing the scheduled rounds…", async () => (await store.pause(), { text: "Paused the scheduled rounds." }));
  }

  return (
    <header class="w-tab-header">
      <div class="w-tab-header-bar">
        <h1 id="tab-title">{props.title}</h1>
        <span class="w-tab-words">{props.words}</span>
        <span class="w-spacer" />
        <Button
          disabled={store.held() || pausing.pending() || store.state.status === null}
          onClick={pauseOrResume}
        >
          {paused() ? "Resume" : "Pause"}
        </Button>
        <Button variant="primary" disabled={store.polling() || polling.pending()}
          onClick={() => void polling.run("Polling GitHub and Slack…", async () => (await store.round(), { text: "Polled GitHub and Slack." }))}
        >
          {store.polling() || polling.pending() ? "Polling…" : "Poll now"}
        </Button>
      </div>
      <FeedbackLine feedback={pausing} held={false} />
      <FeedbackLine feedback={polling} held={false} />
    </header>
  );
}
