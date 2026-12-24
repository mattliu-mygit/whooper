import { createRoot, flush } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { CallError, type PageMessage } from "./protocol";
import { createPageStore, HOLD_MS, ACTIVITY, CHAT_CHANGED, UNREAD } from "./store";

/** A store wired to a host the test answers by hand. */
function storeWithHost() {
  const posted: PageMessage[] = [];
  let toPage: (data: unknown) => void = () => {};
  const store = createRoot(() =>
    createPageStore({
      post: (message) => posted.push(message as PageMessage),
      listen: (receive) => {
        toPage = receive;
        return () => {};
      },
    }),
  );
  const send = (message: object) => toPage({ version: 2, ...message });
  /** The id of the last call of action. */
  const lastCall = (action: string) => posted.flatMap((m) => (m.type === "call" && m.action === action ? [m.id] : [])).at(-1)!;
  const held = () => (flush(), store.held());
  /** The arguments of each call of action. */
  const calls = (action: string) => posted.flatMap((m) => (m.type === "call" && m.action === action ? [m.args] : []));
  /** Lets the promises waiting on a reply go on. */
  const settle = async () => {
    for (let i = 0; i < 10; i++) await Promise.resolve();
  };
  /** Answers the read of the open review's chats, whooper show --asks, once the store sent it. */
  const replyChats = async () => {
    await settle();
    const read = posted.flatMap((m) => (m.type === "call" && m.action === "show-review" && m.args.includes("--asks") ? [m.id] : [])).at(-1)!;
    send({ type: "result", reply_to: read, json: { run_id: "r1", chats: [] } });
  };
  return { store, send, lastCall, held, calls, settle, replyChats };
}

describe("the page store", () => {
  beforeEach(() => vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] }));
  afterEach(() => vi.useRealTimers());

  it("reads the review again before a failed Ask panel question rejects", async () => {
    const { store, send, lastCall, calls, settle } = storeWithHost();
    const shown = { run_id: "r1", outcome: "failed" };
    send({ type: "open", route: "/reviews/r1" });
    send({ type: "result", reply_to: lastCall("show-review"), json: shown });
    await settle();
    const reads = calls("show-review").length;
    let rejected: Error | null = null;
    const asked = store.askInPanel("Why?", null).catch((e: Error) => (rejected = e));
    send({ type: "error", reply_to: lastCall("ask"), message: "whooper-ask: the review is still running" });
    await settle();
    expect(calls("show-review")).toHaveLength(reads + 1);
    expect(rejected).toBeNull();
    send({ type: "result", reply_to: lastCall("show-review"), json: shown });
    await asked;
    expect(rejected!.message).toBe("whooper-ask: the review is still running");
  });

  it("numbers its calls above those of the page it reloads, so a reply to the old page's Ask is not taken for its own call", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
    vi.setSystemTime(new Date("2031-07-27T10:00:00Z"));
    const before = storeWithHost();
    before.send({ type: "open", route: "/reviews/r1" });
    void before.store.askInPanel("Why?", null).catch(() => {});
    const old = before.lastCall("ask");
    // The reloaded page, a moment later, reads the review.
    vi.setSystemTime(Date.now() + 1);
    const after = storeWithHost();
    after.send({ type: "open", route: "/reviews/r1" });
    const read = after.lastCall("show-review");
    expect(read).toBeGreaterThan(old);
    after.send({ type: "result", reply_to: old, json: { chat: "0a".repeat(16) } });
    flush();
    expect(after.store.state.shown).toBeNull();
  });

  it("holds the action buttons while an action runs, for HOLD_MS after its reply, and HOLD_MS after an open in that time", async () => {
    const { store, send, lastCall, held } = storeWithHost();
    send({ type: "open", route: "/reviews/r1" });
    expect(held()).toBe(false);

    const skipped = store.park();
    expect(held()).toBe(true);
    send({ type: "result", reply_to: lastCall("park"), json: "parked o/r#1\n" });
    await skipped;
    expect(held()).toBe(true);

    // Prompting Time opens the next item 400 ms after the reply, which holds the buttons 600 ms more.
    vi.advanceTimersByTime(400);
    send({ type: "open", route: "/reviews/r2" });
    vi.advanceTimersByTime(HOLD_MS - 1);
    expect(held()).toBe(true);
    vi.advanceTimersByTime(1);
    expect(held()).toBe(false);

    // An open after the hold ended holds nothing.
    send({ type: "open", route: "/reviews/r3" });
    expect(held()).toBe(false);
  });

  it("holds after a failed action too, and rejects with the host's stage, exit code, and stderr", async () => {
    const { store, send, lastCall, held } = storeWithHost();
    send({ type: "open", route: "/reviews/r1" });
    const submitted = store.submit();
    const stderr = "whooper-submit: nothing posted: the review @-mentions someone\n";
    send({ type: "error", reply_to: lastCall("submit"), message: stderr.trim(), stage: "preview", exit_code: 12, stderr });
    const error = await submitted.catch((e: unknown) => e);
    expect(error).toBeInstanceOf(CallError);
    expect((error as CallError).message).toBe(stderr.trim());
    expect((error as CallError).failure).toEqual({ stage: "preview", exit_code: 12, stderr });
    expect(held()).toBe(true);
    vi.advanceTimersByTime(HOLD_MS);
    expect(held()).toBe(false);
  });

  it("runs an action on several runs with one call of --item each, holding until it replies, and reads the lists once before it resolves", async () => {
    const { store, send, lastCall, held, calls } = storeWithHost();
    /** Answers the lists' reads the action starts once its call replies, which it waits for. */
    const answerReads = async (count: number) => {
      for (let i = 0; i < 20 && calls("reviews").length < count; i++) await Promise.resolve();
      expect([calls("status"), calls("reviews")].map((c) => c.length)).toEqual([count, count]);
      send({ type: "result", reply_to: lastCall("status"), json: {} });
      send({ type: "result", reply_to: lastCall("reviews"), json: { since: null, reviews: [] } });
    };
    const several = store.actOn("remove", ["r1", "r2"], ["--undo"]);
    expect(calls("remove")).toEqual([["--item", "r1", "--item", "r2", "--undo"]]);
    expect(held()).toBe(true);
    expect(calls("status")).toEqual([]);
    send({
      type: "result",
      reply_to: lastCall("remove"),
      json: { format: 1, results: [{ item: "r1", result: "unmarked r1 as removed" }, { item: "r2", error: "whooper-remove: no run r2 in the state folder's runs" }] },
    });
    await answerReads(1);
    expect(await several).toEqual([
      { id: "r1", printed: "unmarked r1 as removed" },
      { id: "r2", error: "whooper-remove: no run r2 in the state folder's runs" },
    ]);
    expect([calls("status"), calls("reviews")]).toEqual([[[]], [["--since", expect.any(String)]]]);
    vi.advanceTimersByTime(HOLD_MS);
    expect(held()).toBe(false);
    // One run goes by its ID alone, and a refusal fails it with the command's words.
    const one = store.actOn("park", ["r3"]);
    expect(calls("park")).toEqual([["r3"]]);
    send({ type: "error", reply_to: lastCall("park"), message: "whooper-park: no run r3 in the state folder's runs" });
    await answerReads(2);
    expect(await one).toEqual([{ id: "r3", error: "whooper-park: no run r3 in the state folder's runs" }]);
  });

  it("runs an action on more runs than one call's 64 arguments hold in calls one after another, saying how far it got, and fails only a failed call's runs", async () => {
    const { store, send, lastCall, held, calls } = storeWithHost();
    const ids = Array.from({ length: 33 }, (_, i) => `r${i + 1}`);
    const progress = vi.fn();
    const all = store.actOn("remove", ids, [], progress);
    // The first call holds 32 runs, 64 arguments; the next waits for its reply.
    expect(calls("remove")).toEqual([ids.slice(0, 32).flatMap((id) => ["--item", id])]);
    send({ type: "error", reply_to: lastCall("remove"), message: "whooper-remove: the state folder is locked" });
    for (let i = 0; i < 20 && calls("remove").length < 2; i++) await Promise.resolve();
    expect(progress).toHaveBeenCalledWith(32, 33);
    // The last run goes by its ID alone, which prints its line.
    expect(calls("remove")[1]).toEqual(["r33"]);
    expect(held()).toBe(true);
    send({ type: "result", reply_to: lastCall("remove"), json: "marked r33 as removed\n" });
    for (let i = 0; i < 20 && calls("reviews").length < 1; i++) await Promise.resolve();
    send({ type: "result", reply_to: lastCall("status"), json: {} });
    send({ type: "result", reply_to: lastCall("reviews"), json: { since: null, reviews: [] } });
    const outcomes = await all;
    expect(outcomes).toHaveLength(33);
    expect(outcomes[0]).toEqual({ id: "r1", error: "whooper-remove: the state folder is locked" });
    expect(outcomes[32]).toEqual({ id: "r33", printed: "marked r33 as removed" });
    expect(progress).toHaveBeenCalledTimes(1);
  });

  it("reads the lists from midnight of the span's first day, and drops a reply for a span the user left", async () => {
    const { store, send, lastCall, calls } = storeWithHost();
    send({ type: "open", route: "/" });
    const midnight = new Date();
    midnight.setHours(0, 0, 0, 0);
    expect(calls("reviews")).toEqual([["--since", midnight.toISOString()]]);
    const today = lastCall("reviews");
    store.setSpan("week");
    const week = new Date(midnight.getFullYear(), midnight.getMonth(), midnight.getDate() - 6);
    expect(calls("reviews").at(-1)).toEqual(["--since", week.toISOString()]);
    store.setSpan("all");
    expect(calls("reviews").at(-1)).toEqual([]);
    send({ type: "result", reply_to: today, json: { since: midnight.toISOString(), reviews: [] } });
    await Promise.resolve();
    flush();
    expect(store.state.listed).toBeNull();
    send({ type: "result", reply_to: lastCall("reviews"), json: { since: null, reviews: [] } });
    for (let i = 0; i < 5; i++) await Promise.resolve();
    flush();
    expect(store.state.listed).toEqual({ since: null, reviews: [] });
  });

  it("holds no button while an ask runs, so other actions stay usable, and every button for HOLD_MS after its reply", async () => {
    const { store, send, lastCall, held, replyChats } = storeWithHost();
    send({ type: "open", route: "/reviews/r1" });
    const asked = store.askInPanel("Why?", null);
    expect(held()).toBe(false);

    // Park runs and ends while the ask still runs, and holds the buttons HOLD_MS after its reply.
    const skipped = store.park();
    expect(held()).toBe(true);
    send({ type: "result", reply_to: lastCall("park"), json: "parked o/r#1\n" });
    await skipped;
    vi.advanceTimersByTime(HOLD_MS);
    expect(held()).toBe(false);

    const chat = "0a".repeat(16);
    send({ type: "result", reply_to: lastCall("ask"), json: { chat, state: {} } });
    await replyChats();
    expect(await asked).toEqual({ chat });
    expect(held()).toBe(true);
    vi.advanceTimersByTime(HOLD_MS - 1);
    expect(held()).toBe(true);
    vi.advanceTimersByTime(1);
    expect(held()).toBe(false);
  });

  it("leaves the hold to an action that still runs when an ask's reply arrives", async () => {
    const { store, send, lastCall, held, replyChats } = storeWithHost();
    send({ type: "open", route: "/reviews/r1" });
    const asked = store.askInPanel("Why?", null);
    const submitted = store.submit();
    const chat = "0a".repeat(16);
    send({ type: "result", reply_to: lastCall("ask"), json: { chat, state: {} } });
    await replyChats();
    expect(await asked).toEqual({ chat });
    vi.advanceTimersByTime(HOLD_MS);
    expect(held()).toBe(true);
    send({ type: "result", reply_to: lastCall("submit"), json: "posted\n" });
    await submitted;
    vi.advanceTimersByTime(HOLD_MS - 1);
    expect(held()).toBe(true);
    vi.advanceTimersByTime(1);
    expect(held()).toBe(false);
  });

  it("leaves out the files of a run that nothing the page shows is read from", () => {
    const run = "runs/20310727T010246Z-101";
    const left = [
      `${run}/stdout.log`,
      `${run}/stderr.log`,
      `${run}/transcript.json`,
      `${run}/transcript.jsonl`,
      `${run}/log.md`,
      `${run}/setup.log`,
      `${run}/teardown.log`,
      `${run}/prompt.md`,
      `${run}/tmp`,
      `${run}/tmp/go-build1/b001/_pkg_.a`,
      `${run}/sessions/2/tmp`,
      `${run}/sessions/2/tmp/uv-cache/archive-v0/x.py`,
      `${run}/head/internal/cache.go`,
      `${run}/base`,
      `${run}/asks/2.prompt.md`,
      `${run}/asks/2.transcript.jsonl`,
      "locks/example-org-widgets-101/work/clone/x.go",
      "run.log",
    ];
    const read = [
      `${run}/findings.json`,
      `${run}/drafts.json`,
      `${run}/diff.patch`,
      `${run}/failure.json`,
      `${run}/submit.json`,
      `${run}/headline.json`,
      `${run}/sessions/2/run.json`,
      "locks/example-org-widgets-101/pid",
      "locks/example-org-widgets-101/run_id",
      "rounds.jsonl",
      "poll/github.json",
    ];
    expect(left.filter((file) => !UNREAD.test(file))).toEqual([]);
    expect(read.filter((file) => UNREAD.test(file))).toEqual([]);
  });

  it("reads the open review's chats alone for a chat its host writes, and nothing for the chats' other files", () => {
    const chat = `chats/${"0a".repeat(16)}`;
    for (const file of [`${chat}/items.jsonl`, `${chat}/chat.json`, `${chat}/.chat.json.Ab12Cd`]) {
      expect(CHAT_CHANGED.test(file)).toBe(true);
      expect(UNREAD.test(file)).toBe(true);
    }
    for (const file of [`${chat}/transcript/stream.jsonl`, `${chat}/github-reads.jsonl`, "chats/.changes", "chats/.lock"]) {
      expect(CHAT_CHANGED.test(file)).toBe(false);
      expect(UNREAD.test(file)).toBe(true);
    }
  });

  it("names a review's steps and its setup.log by run, which no whole read of the review reads again for", () => {
    const run = "runs/20310727T010246Z-12";
    for (const file of [`${run}/activity.jsonl`, `${run}/setup.log`]) {
      expect(ACTIVITY.exec(file)?.[1]).toBe("20310727T010246Z-12");
      expect(UNREAD.test(file)).toBe(true);
    }
    for (const other of [`${run}/sessions/2/setup.log`, `${run}/activity.json`, `${run}/progress.json`]) expect(ACTIVITY.test(other)).toBe(false);
  });
});
