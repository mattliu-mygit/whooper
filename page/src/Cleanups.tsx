import { For, Show } from "solid-js";
import { Button, StatusDot } from "solid-ditto";
import { createFeedback, FeedbackLine } from "./feedback";
import type { FailedCleanup } from "./protocol";
import type { PageStore } from "./store";
import { TabHeader } from "./TabHeader";
import { shortDate } from "./text";

/**
 * The Cleanups tab, at /cleanups, which the sidebar shows while a teardown script failed: each failed
 * cleanup, newest first, with why, when, the script and checkout folder, and its log's last lines,
 * and Clean up, which runs the script again with the variables it ran with (whooper cleanup); one that
 * succeeds leaves the list. A teardown script removes what the setup script started, such as
 * containers, so one that failed leaves them running.
 */
export function CleanupsTab(props: { store: PageStore }) {
  const store = props.store;
  const cleanups = () => store.state.status?.cleanups ?? [];
  return (
    <>
      <TabHeader store={store} title="Cleanups" words="Teardown scripts that failed" />
      <div class="w-tab-body">
        <Show when={store.state.status}>
          <Show when={cleanups().length > 0} fallback={<p class="w-empty">No cleanup failed.</p>}>
            <p class="w-tab-hint">What the setup script started may still run. Fix the cause, then Clean up runs the teardown script again.</p>
            <For each={cleanups()} keyed={(c) => c.id}>
              {(cleanup) => <Cleanup store={store} cleanup={cleanup()} />}
            </For>
          </Show>
        </Show>
      </div>
    </>
  );
}

/** What a failed cleanup cleaned up after, such as "widgets#12 · review teardown". */
function cleanupName(cleanup: FailedCleanup): string {
  const repo = cleanup.repo.split("/").pop() || cleanup.repo;
  const what = cleanup.kind === "ask" ? "Ask conversation teardown" : "review teardown";
  return cleanup.pr === null ? `${repo} · ${what}` : `${repo}#${cleanup.pr} · ${what}`;
}

/** One failed cleanup: what it ran after, why it failed and when, its log's last lines, and Clean up. */
function Cleanup(props: { store: PageStore; cleanup: FailedCleanup }) {
  const feedback = createFeedback();
  const headingId = () => `cleanup-${props.cleanup.id}`;
  return (
    <section class="w-cause" aria-labelledby={headingId()}>
      <h2 id={headingId()}>
        <StatusDot status="error" />
        {cleanupName(props.cleanup)}
      </h2>
      <p class="w-row-detail">
        {props.cleanup.script} {props.cleanup.why} · {shortDate(props.cleanup.at)}
      </p>
      <Show when={props.cleanup.log_tail}>
        <pre class="w-cleanup-log" aria-label="The log's last lines">
          {props.cleanup.log_tail}
        </pre>
      </Show>
      <p class="w-hint">Log: {props.cleanup.log}</p>
      <Button
        disabled={feedback.pending()}
        onClick={() =>
          void feedback.run("Cleaning up…", async () => {
            await props.store.cleanUp(props.cleanup.id);
            return {};
          })
        }
      >
        Clean up
      </Button>
      <FeedbackLine feedback={feedback} held={false} />
    </section>
  );
}
