import { createSignal, onCleanup, Show } from "solid-js";
import { Button } from "@prompting-time/ui";
import { createFeedback, FeedbackLine } from "./feedback";
import type { PageStore } from "./store";
import { ago, plural } from "./text";

/**
 * The header of one of the page's tabs: its title, one line about it, and Whooper's own controls:
 * Sync beside when the last sync ran, Pause or Resume, and Poll now, the manifest's sync, pause,
 * resume, and round actions. Start and Stop stay in Prompting Time, which starts and stops
 * bin/whooper-run; no action of Whooper's does either. Under the bar, a line says at once what the
 * pressed control does, "Syncing 7 PRs…" or "Pausing the scheduled rounds…", then what it did or
 * "Failed:" and why; Sync also starts the queued re-reviews and follow-ups, whatever the hours, and
 * says so, "Synced: 1 with new commits, 1 re-review queued · started 1 re-review". Poll now says Polling… while a round runs, which can take minutes; it and Sync
 * each have their own line and hold no other button.
 */
export function TabHeader(props: { store: PageStore; title: string; words: string }) {
  const store = props.store;
  const pausing = createFeedback();
  const polling = createFeedback();
  const syncing = createFeedback();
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

  function sync() {
    const count = store.state.status?.sync?.to_ask;
    void syncing.run(count ? `Syncing ${plural(count, "PR")}…` : "Syncing…", async () => {
      const printed = await store.sync();
      if (printed.result === "failed") return { failed: printed.message };
      // What the sync started of the reviews it, or earlier syncs, queued, such as "started 3 re-reviews".
      const started = printed.start?.words;
      return { text: `Synced: ${printed.message}${started ? ` · ${started}` : ""}` };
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
        <Button disabled={syncing.pending()} onClick={sync}>
          Sync
        </Button>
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
      <FeedbackLine feedback={syncing} held={false} />
      <FeedbackLine feedback={pausing} held={false} />
      <FeedbackLine feedback={polling} held={false} />
    </header>
  );
}
