import type { JSX } from "@solidjs/web";
import { createSignal, For, onCleanup, Show } from "solid-js";
import { Button, ConfirmDialog, StatusDot, createFeedback, FeedbackLine } from "solid-ditto";
import { Details, providerName } from "./Details";
import { CallError } from "solid-ditto/plugin-page";
import type { Dot, LeftItem, RunningItem, StuckItem } from "./protocol";
import type { PageStore } from "./store";
import { TabHeader } from "./TabHeader";
import { plural, shortDate, spanWords } from "./text";

/**
 * The Processes tab, at /processes (wooper processes), always in the sidebar with how much is stuck,
 * in three sections:
 * - Stuck: work that waits on the user, newest first, one card each with the buttons that unstick it:
 *   a review whose fixes pushed but whose post failed (Post review… while its PR is open, and I posted
 *   it), a teardown script that failed (Clean up, which runs it again with the variables it ran with)
 *   or that nothing will run (Run teardown now), and a stalled review (Stop…). One that succeeds
 *   leaves the list.
 * - Running: each live Wooper process, with what it does, where, and how long it has run, or, for a
 *   helper that ends on its own, when it ends. Work the user started or Wooper starts again has
 *   Stop…, a kept sandbox's keeper Delete sandbox…, and the rest no button.
 * - Left behind: what stopped reviews left that the next round removes, with each one's size, and
 *   Clear all, which removes it now.
 * Stop…, Delete sandbox…, and Clear all ask first in the page; Post review… gets Prompting Time's
 * confirmation. Each button's line says what it did or why Wooper refused, and the tab reads the
 * list again after it. It reads the list as it opens and again while it shows, as files change.
 */
export function ProcessesTab(props: { store: PageStore }) {
  const store = props.store;
  // Running ages count on as the page stays open.
  const [now, setNow] = createSignal(new Date());
  const timer = setInterval(() => setNow(new Date()), 30_000);
  onCleanup(() => clearInterval(timer));
  return (
    <>
      <TabHeader store={store} title="Processes" words="What's stuck, what runs, and what was left" />
      <div class="w-tab-body">
        <Show when={store.state.processes}>
          {(listed) => (
            <div class="w-sections w-processes">
              <Section id="stuck" dot="error" title="Stuck" count={listed().stuck.length}>
                <Show when={listed().stuck.length > 0} fallback={<p class="w-empty">Nothing is stuck.</p>}>
                  <For each={listed().stuck} keyed={(item) => item.id}>
                    {(item) => <Stuck store={store} item={item()} />}
                  </For>
                </Show>
              </Section>
              <Section id="running" dot="running" title="Running" count={listed().running.length}>
                <Show when={listed().running.length > 0} fallback={<p class="w-empty">No Wooper process runs.</p>}>
                  <ul class="w-rows" aria-label="Running">
                    <For each={listed().running} keyed={(item) => item.id}>
                      {(item) => <Running store={store} item={item()} now={now()} />}
                    </For>
                  </ul>
                </Show>
                <p class="w-tab-hint">Pause stops new rounds. Prompting Time starts and stops wooper run.</p>
              </Section>
              <LeftBehind store={store} items={listed().left_behind} />
            </div>
          )}
        </Show>
      </div>
    </>
  );
}

/** One of the tab's sections: its dot, name, and count, with its button after them, then what it holds. */
function Section(props: { id: string; dot: Dot; title: string; count: number; action?: JSX.Element; children: JSX.Element }) {
  const headingId = () => `processes-${props.id}`;
  return (
    <section class="w-section" aria-labelledby={headingId()}>
      <div class="w-section-head">
        <h2 class="w-section-title" id={headingId()}>
          <StatusDot status={props.dot} />
          <span>
            {props.title} · {props.count}
          </span>
        </h2>
        {props.action}
      </div>
      {props.children}
    </section>
  );
}

/** What Stop… or Delete sandbox… asks before it stops a running process, by its kind: the dialog's
 * question, its confirm button, and what stopping does; null for a process that ends on its own or that
 * Prompting Time starts and stops, which has no button. */
const STOPS: Record<RunningItem["kind"], { button: string; question: string; confirm: string; does: string } | null> = {
  review: {
    button: "Stop…",
    question: "Stop this review?",
    confirm: "Stop review",
    does: "Wooper stops the review and the processes it started, as Stop on its page does. Rerun starts it again.",
  },
  ask: {
    button: "Stop…",
    question: "Stop this ask?",
    confirm: "Stop ask",
    does: "Wooper stops the ask's answer and the processes it started, as Stop in its conversation does.",
  },
  fix: {
    button: "Stop…",
    question: "Stop this fix agent?",
    confirm: "Stop fix agent",
    does: "Wooper stops the fix agent and the processes it started, as Stop in its conversation does.",
  },
  sync: { button: "Stop…", question: "Stop this sync?", confirm: "Stop sync", does: "Wooper stops the sync and the processes it started." },
  sandbox_run: {
    button: "Stop…",
    question: "Stop this sandbox run?",
    confirm: "Stop sandbox run",
    does: "Wooper stops the command that runs in the sandbox and the processes it started.",
  },
  keeper: {
    button: "Delete sandbox…",
    question: "Delete this sandbox now?",
    confirm: "Delete sandbox",
    does: "Wooper deletes the kept sandbox now rather than when its keeper would, running the repo's teardown command first. It refuses while a check or follow-up still uses it.",
  },
  run: null,
  round: null,
  host: null,
  reaper: null,
  teardown_watcher: null,
};

/** The page's question before Stop…, Delete sandbox…, or Clear all, mounted only while it asks, since
 * the lists' keys stand aside for any dialog in the page. Cancel sends nothing. */
function AskFirst(props: {
  open: boolean;
  question: string;
  confirm: string;
  onConfirm: () => void;
  onCancel: () => void;
  children: JSX.Element;
}) {
  return (
    <Show when={props.open}>
      <ConfirmDialog open title={props.question} confirmLabel={props.confirm} onConfirm={props.onConfirm} onCancel={props.onCancel}>
        {props.children}
      </ConfirmDialog>
    </Show>
  );
}

/** One stuck item's card: what waits, why and since when, and its buttons: Post review… while its PR
 * is open and I posted it for a review whose post failed, Clean up with its log's last lines for a
 * failed teardown, Run teardown now for a pending one, and Stop… for a stalled review. */
function Stuck(props: { store: PageStore; item: StuckItem }) {
  const feedback = createFeedback();
  const [asking, setAsking] = createSignal(false);
  const headingId = () => `stuck-${props.item.id}`;
  /** Says pending at once, runs work, then says what it printed, or why it failed. */
  const run = (pending: string, work: () => Promise<string>) => void feedback.run(pending, async () => ({ text: await work() }));
  // Post review…: Prompting Time shows the review and confirms it first; a cancel says nothing.
  const postReview = (runId: string) =>
    void feedback.run("Posting the review…", async () => {
      try {
        await props.store.postUnposted(runId);
        return { text: "Posted the review on GitHub." };
      } catch (e) {
        if (e instanceof CallError && e.failure.stage === "cancelled") return {};
        throw e;
      }
    });
  return (
    <section class="w-cause" aria-labelledby={headingId()}>
      <h2 id={headingId()}>
        <StatusDot status="error" />
        {props.item.title}
      </h2>
      <p class="w-row-detail">{[props.item.detail, props.item.at ? shortDate(props.item.at) : ""].filter(Boolean).join(" · ")}</p>
      <Show when={props.item.cleanup}>
        {(cleanup) => (
          <>
            <Show when={cleanup().log_tail}>
              <pre class="w-cleanup-log" aria-label="The log's last lines">
                {cleanup().log_tail}
              </pre>
            </Show>
            <p class="w-hint">Log: {cleanup().log}</p>
            <Button
              disabled={feedback.pending()}
              onClick={() =>
                void feedback.run("Cleaning up…", async () => {
                  await props.store.cleanUp(cleanup().id);
                  return {};
                })
              }
            >
              Clean up
            </Button>
          </>
        )}
      </Show>
      <Show when={props.item.kind === "unposted" && props.item.run_id}>
        {(runId) => (
          <span class="w-banner-actions">
            <Show when={props.item.pr_open}>
              <Button variant="primary" disabled={feedback.pending()} onClick={() => postReview(runId())}>
                Post review…
              </Button>
            </Show>
            <Button
              disabled={feedback.pending()}
              onClick={() =>
                run("Recording that you posted it…", async () => {
                  await props.store.markPosted(runId());
                  return "Recorded that you posted the review on GitHub.";
                })
              }
            >
              I posted it
            </Button>
          </span>
        )}
      </Show>
      <Show when={props.item.kind === "pending_teardown"}>
        <Button
          disabled={feedback.pending()}
          onClick={() => run("Running the teardown script…", () => props.store.runPendingTeardown(props.item.id.slice("pending:".length)))}
        >
          Run teardown now
        </Button>
      </Show>
      <Show when={props.item.kind === "stalled" && props.item.run_id}>
        {(runId) => (
          <>
            <Button disabled={feedback.pending()} onClick={() => setAsking(true)}>
              Stop…
            </Button>
            <AskFirst
              open={asking()}
              question={STOPS.review!.question}
              confirm={STOPS.review!.confirm}
              onConfirm={() => {
                setAsking(false);
                run("Stopping the review…", () => props.store.stopProcess(`review:${runId()}`));
              }}
              onCancel={() => setAsking(false)}
            >
              <p>
                <strong>{props.item.title}</strong>
              </p>
              <p>It shows no progress. {STOPS.review!.does}</p>
            </AskFirst>
          </>
        )}
      </Show>
      <FeedbackLine line={feedback.line()} held={false} />
    </section>
  );
}

/** One running process's row: what it is and does, where, and how long it has run or when it ends,
 * with Stop… or Delete sandbox… when its kind has one (STOPS). */
function Running(props: { store: PageStore; item: RunningItem; now: Date }) {
  const feedback = createFeedback();
  const [asking, setAsking] = createSignal(false);
  const age = () => spanWords(props.now.getTime() - Date.parse(props.item.started_at));
  return (
    <li class="w-row w-process-row" data-row={props.item.id}>
      <div class="w-row-open w-process">
        <span class="w-row-title" title={props.item.title}>{props.item.title}</span>
        <Details
          class="w-row-detail"
          mark={props.item.place ? providerName(props.item.place) : null}
          parts={[props.item.detail, props.item.pid === undefined ? null : `pid ${props.item.pid}`, props.item.ends ? `ends ${props.item.ends}` : age()]}
        />
      </div>
      <Show when={STOPS[props.item.kind]}>
        {(stop) => (
          <>
            <Button disabled={feedback.pending()} onClick={() => setAsking(true)}>
              {stop().button}
            </Button>
            <AskFirst
              open={asking()}
              question={stop().question}
              confirm={stop().confirm}
              onConfirm={() => {
                setAsking(false);
                void feedback.run(props.item.kind === "keeper" ? "Deleting the sandbox…" : "Stopping…", async () => ({
                  text: await props.store.stopProcess(props.item.id),
                }));
              }}
              onCancel={() => setAsking(false)}
            >
              <p>
                <strong>{props.item.title}</strong>
              </p>
              <p>{stop().does}</p>
            </AskFirst>
          </>
        )}
      </Show>
      <FeedbackLine line={feedback.line()} held={false} />
    </li>
  );
}

/** bytes as wooper clean says them: 840 MB, 1.2 GB, or 24 KB. */
function size(bytes: number): string {
  const mb = 1024 * 1024;
  if (bytes >= 1024 * mb) return `${(bytes / (1024 * mb)).toFixed(1)} GB`;
  if (bytes >= mb) return `${Math.round(bytes / mb)} MB`;
  return `${Math.round(bytes / 1024)} KB`;
}

/** What each kind left behind is, in a row's detail. */
const LEFT_WORDS: Record<LeftItem["kind"], string> = {
  lock: "PR lock of a review that no longer runs",
  folder: "scratch folder of a review that no longer runs",
  marker: "fix-agent marker",
  sandbox_record: "kept sandbox's record",
};

/** The Left behind section: each thing left and its size, and Clear all, which asks first with the
 * same list and then removes them (wooper processes --clear). */
function LeftBehind(props: { store: PageStore; items: LeftItem[] }) {
  const feedback = createFeedback();
  const [asking, setAsking] = createSignal(false);
  return (
    <Section
      id="left"
      dot="attention"
      title="Left behind"
      count={props.items.length}
      action={
        <Show when={props.items.length > 0}>
          <Button disabled={feedback.pending()} onClick={() => setAsking(true)}>
            Clear all
          </Button>
        </Show>
      }
    >
      <Show when={props.items.length > 0} fallback={<p class="w-empty">Nothing left behind. Each round clears what stopped reviews leave.</p>}>
        <ul class="w-rows" aria-label="Left behind">
          <For each={props.items} keyed={(item) => item.id}>
            {(item) => <Left item={item()} />}
          </For>
        </ul>
      </Show>
      <FeedbackLine line={feedback.line()} held={false} />
      <AskFirst
        open={asking()}
        question={`Clear ${plural(props.items.length, "item")} left behind?`}
        confirm="Clear all"
        onConfirm={() => {
          setAsking(false);
          void feedback.run("Clearing what was left behind…", async () => ({ text: await props.store.clearLeftBehind() }));
        }}
        onCancel={() => setAsking(false)}
      >
        <p>Wooper clears these now rather than at the next round, and starts a keeper for a kept sandbox that has none:</p>
        <ul aria-label="What Clear all removes">
          <For each={props.items} keyed={(item) => item.id}>
            {(item) => <li>{[item().title, item().bytes === undefined ? null : size(item().bytes!)].filter(Boolean).join(" · ")}</li>}
          </For>
        </ul>
      </AskFirst>
    </Section>
  );
}

/** One thing left behind: what it is and its size. */
function Left(props: { item: LeftItem }) {
  return (
    <li class="w-row" data-row={props.item.id}>
      <div class="w-row-open w-process">
        <span class="w-row-title" title={props.item.title}>{props.item.title}</span>
        <Details class="w-row-detail" parts={[LEFT_WORDS[props.item.kind], props.item.bytes === undefined ? null : size(props.item.bytes)]} />
      </div>
    </li>
  );
}
