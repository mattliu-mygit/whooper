import { createRoot, flush } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createFakeWooper, type FakeHostOptions } from "./fakeHost";
import { inMicrotasks } from "./test/connect";
import { NAME_RUN } from "./fixtures";
import { createPageStore, READ_RETRY_MS, READS_AT_ONCE } from "./store";

/** How long each read takes while reviews run, about what review 22 measured on a copy of a Mac's
 * state of 202 runs under load: status up to 5.3 s, reviews up to 1.2 s. */
const SLOW: Record<string, number> = { status: 4000, reviews: 1200, "show-review": 1500, draft: 200 };
/** Three reviews running in parallel, as a round with three review slots runs them. */
const RUNNING = ["20310727T030000Z-201", "20310727T030100Z-202", "20310727T030200Z-203"];
const SKIPPED = "20310727T010246Z-101";

/** The store wired to the fake host, whose reads take as long as SLOW says, with messages going both
 * ways in a microtask, as postMessage delivers them. */
function slowPage(options: FakeHostOptions = {}) {
  const host = createFakeWooper({
    wait: (action) => (SLOW[action] ? new Promise((done) => setTimeout(done, SLOW[action])) : undefined),
    ...options,
  });
  const store = createRoot(() => createPageStore(inMicrotasks(host.link)));
  return { host, store };
}

/** How many reads of the status, the lists, the open review, and its drafts the page sent, and last its
 * reads of the open review's versions (show-review --versions), which go with each read of the lists
 * for files other than the drafts. */
const reads = (host: ReturnType<typeof createFakeWooper>) => [
  host.calls("status").length,
  host.calls("reviews").length,
  host.reviewCalls().length,
  host.calls("draft").length,
  host.calls("show-review").length - host.reviewCalls().length,
];

describe("the page's reads", () => {
  beforeEach(() => vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] }));
  afterEach(() => vi.useRealTimers());

  it("keep at most one read of each kind running through a burst of changes while three reviews run, and end with what Wooper printed after the last change", async () => {
    const { host, store } = slowPage();
    store.open(`/reviews/${NAME_RUN}`);
    await vi.advanceTimersByTimeAsync(5000);
    expect(reads(host)).toEqual([1, 1, 1, 0, 1]);

    // Ten seconds of changes, 40 events, while a park, the drafts, and a pause change from a terminal.
    const burst = host.burst(RUNNING, 40);
    await vi.advanceTimersByTimeAsync(5000);
    await host.fromTerminal("park", [SKIPPED]);
    host.changeFromElsewhere(NAME_RUN, "text", "1", "first words");
    await vi.advanceTimersByTimeAsync(4900);
    host.changeFromElsewhere(NAME_RUN, "text", "1", "the latest words");
    await host.fromTerminal("pause", []);
    await vi.advanceTimersByTimeAsync(200);
    await burst;
    await vi.advanceTimersByTimeAsync(20_000);
    flush();

    expect(host.mostInFlight()).toBeLessThanOrEqual(5);
    // One status read runs at a time, each 4 s, so 10 s of changes and the tail read status 5 times
    // more at most. Only the 4 events that say null bear on the open review, whose drafts.json
    // changes read only the drafts; its versions read as often as the lists at most.
    const [status, reviews, shown, drafts, versions] = reads(host);
    expect(status).toBeLessThanOrEqual(1 + 5);
    expect(reviews).toBeLessThanOrEqual(1 + 10);
    expect(shown).toBeLessThanOrEqual(1 + 4);
    expect(drafts).toBeLessThanOrEqual(2);
    expect(versions).toBeLessThanOrEqual(1 + 10);
    expect(store.state.status?.paused).toBe(true);
    expect(store.state.listed?.reviews.find((review) => review.run_id === SKIPPED)?.hold).toBe("parked");
    expect(store.state.review?.drafts.findings["1"].text).toBe("the latest words");
  });

  it("stay within READS_AT_ONCE when every event may change anything, and read nothing for the files no read prints from", async () => {
    const { host, store } = slowPage();
    store.open(`/reviews/${NAME_RUN}`);
    await vi.advanceTimersByTimeAsync(5000);
    for (let i = 0; i < 40; i++) {
      host.changed(null);
      await vi.advanceTimersByTimeAsync(250);
    }
    await vi.advanceTimersByTimeAsync(20_000);
    // The status, the lists, the open review, and its versions.
    expect(host.mostInFlight()).toBeLessThanOrEqual(4);
    const [status, reviews, shown] = reads(host);
    expect(status).toBeLessThanOrEqual(1 + 5);
    expect(reviews).toBeLessThanOrEqual(1 + 10);
    expect(shown).toBeLessThanOrEqual(1 + 8);

    const before = reads(host);
    host.changed(RUNNING.flatMap((run) => [`runs/${run}/transcript.jsonl`, `runs/${run}/head/go.mod`, `runs/${run}/tmp/x`, `runs/${run}/asks/1.stderr.log`]));
    await vi.advanceTimersByTimeAsync(10_000);
    expect(reads(host)).toEqual(before);
  });

  it("run at most READS_AT_ONCE at once, the rest in turn, while an action the user presses goes at once", async () => {
    const { host, store } = slowPage();
    // Opening ten reviews in a row reads each, and the lists once.
    for (let i = 0; i < 10; i++) store.open(`/reviews/${i === 9 ? NAME_RUN : `20310727T03000${i}Z-30${i}`}`);
    await vi.advanceTimersByTimeAsync(0);
    expect(host.mostInFlight()).toBe(READS_AT_ONCE);
    const skipped = store.park();
    await vi.advanceTimersByTimeAsync(0);
    expect(host.calls("park")).toEqual([[NAME_RUN]]);
    expect(host.mostInFlight()).toBe(READS_AT_ONCE + 1);
    await skipped;
    await vi.advanceTimersByTimeAsync(20_000);
    flush();
    expect(store.state.review?.run_id).toBe(NAME_RUN);
  });

  it("try a failed read again quietly, and say why only once READ_TRIES failed", async () => {
    let refusals = 2;
    const { host, store } = slowPage({ refuse: (action) => (action === "status" && refusals-- > 0 ? "wooper status: a review rewrote run.json" : null) });
    store.open("/");
    await vi.advanceTimersByTimeAsync(SLOW.status);
    flush();
    expect(store.state.loadError).toBeNull();
    await vi.advanceTimersByTimeAsync(2 * (READ_RETRY_MS + SLOW.status));
    flush();
    expect(store.state.status).not.toBeNull();
    expect(store.state.loadError).toBeNull();
    expect(host.calls("status")).toHaveLength(3);

    refusals = 3;
    store.open("/past");
    await vi.advanceTimersByTimeAsync(3 * SLOW.status + 2 * READ_RETRY_MS);
    flush();
    expect(store.state.loadError).toBe("wooper status: a review rewrote run.json");
  });
});
