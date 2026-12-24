import { fireEvent, screen, waitFor, within } from "@testing-library/dom";
import { afterEach, describe, expect, it, vi } from "vitest";
import { NAME_RUN, status as fixtureStatus } from "./fixtures";
import type { Ask, Progress, WhooperStatus } from "./protocol";
import { renderWithFakeHost } from "./test/connect";
import { openReview, SLOW, walkthrough } from "./test/review";

// What a running review's and an ask's watchdog says (src/watch.rs): the step and its time on the
// Reviewing row and the review's header, counting on by the second; once stalled, the warning with
// Stop and Rerun review; and an answer that stalled, with Retry, or Offline.

/** An hour after NAME_RUN started, so the Reviews list shows it today. */
const NOW = new Date("2031-07-27T03:10:00Z");
const ago = (ms: number) => new Date(NOW.getTime() - ms).toISOString();

function progress(fields: Partial<Progress> = {}): Progress {
  return {
    phase: "agent",
    label: "Agent",
    phase_started_at: ago(12 * 60_000),
    command: null,
    last_activity_at: ago(20_000),
    stall_minutes: 10,
    stalled_since: null,
    offline: false,
    recoveries: [],
    recoveries_left: 2,
    ...fields,
  };
}

/** The fixtures' status with NAME_RUN's review running with this progress, as whooper-status lists
 * it: Reviewing, with the progress's words in its detail, and Stop and Rerun once it stalled. */
function runningStatus(p: Progress, words: string): Partial<WhooperStatus> {
  const base = fixtureStatus();
  const stalled = !!p.stalled_since;
  return {
    reviews: base.reviews.map((r) =>
      r.run_id === NAME_RUN ? { ...r, outcome: "running", ended_at: null, needs_you: false, verdict: null, findings: 0, progress: p } : r,
    ),
    items: base.items.map((item) =>
      item.id === NAME_RUN
        ? { ...item, group: "reviewing", dot: stalled ? "attention" : "running", detail: `widgets#133 · @ana · ${words}`, progress_words: words,
            actions: stalled ? ["stop", "rerun", "park"] : ["park"] }
        : item,
    ),
  };
}

const row = () => document.querySelector<HTMLElement>(`[data-row="${NAME_RUN}"]`)!;
const detail = () => row().querySelector(".w-row-detail")!.textContent;

describe("a running review's progress", () => {
  afterEach(() => vi.useRealTimers());

  it("says the step, how long it ran, and the last activity on its Reviewing row, and counts on as time passes", async () => {
    vi.useFakeTimers({ toFake: ["Date"], now: NOW });
    renderWithFakeHost({ openOnReady: "/", status: runningStatus(progress(), "Agent since 11:48 AM") });
    await waitFor(() => expect(row()).toBeTruthy(), SLOW);
    expect(detail()).toBe("widgets#133 · @ana · Agent · 12 min · last activity 20 s ago");
    vi.setSystemTime(new Date(NOW.getTime() + 60_000));
    await waitFor(() => expect(detail()).toBe("widgets#133 · @ana · Agent · 13 min · last activity 1 min ago"), { timeout: 8_000 });
  }, 30_000);

  it("says a setup's last line of output on its row while it runs", async () => {
    vi.useFakeTimers({ toFake: ["Date"], now: NOW });
    const setup = { phase: "setup", label: "Setup", phase_started_at: ago(3 * 60_000), command: "cli.js serve", last_output: "Go: downloaded head's modules." };
    renderWithFakeHost({ openOnReady: "/", status: runningStatus(progress(setup), "Setup since 12:07 PM") });
    await waitFor(() => expect(row()).toBeTruthy(), SLOW);
    expect(detail()).toBe("widgets#133 · @ana · Setup · 3 min · last activity 20 s ago · Go: downloaded head's modules.");
  }, 30_000);

  it("names a stalled setup's last line of output rather than the command this Mac runs for it", async () => {
    vi.useFakeTimers({ toFake: ["Date"], now: NOW });
    const stalled = progress({ phase: "setup", label: "Setup", command: "cli.js serve", last_output: "Frontend: bun install", stalled_since: ago(12 * 60_000), last_activity_at: ago(12 * 60_000) });
    renderWithFakeHost({ openOnReady: "/", status: runningStatus(stalled, "No progress since 11:58 AM · setup: Frontend: bun install") });
    await waitFor(() => expect(row()).toBeTruthy(), SLOW);
    expect(detail()).toBe("widgets#133 · @ana · No progress for 12 min · setup: Frontend: bun install");
  }, 30_000);

  it("names a stalled step on a provider and the provider rather than the provider's process", async () => {
    vi.useFakeTimers({ toFake: ["Date"], now: NOW });
    const stalled = progress({ phase: "test-gaps", label: "Test gaps", command: null, provider: "coreweave", stalled_since: ago(12 * 60_000), last_activity_at: ago(12 * 60_000) });
    renderWithFakeHost({ openOnReady: "/", status: runningStatus(stalled, "No progress since 11:58 AM · test-gaps on coreweave") });
    await waitFor(() => expect(row()).toBeTruthy(), SLOW);
    expect(detail()).toBe("widgets#133 · @ana · No progress for 12 min · test-gaps on coreweave");
  }, 30_000);

  it("warns on the row of a review that stalled, with the command it waits on, and its menu stops it", async () => {
    vi.useFakeTimers({ toFake: ["Date"], now: NOW });
    const stalled = progress({ phase: "setup", label: "Setup", command: "git fetch --quiet origin", stalled_since: ago(12 * 60_000), last_activity_at: ago(12 * 60_000) });
    const host = renderWithFakeHost({ openOnReady: "/", status: runningStatus(stalled, "No progress since 11:48 AM · waiting on git fetch --quiet origin") });
    await waitFor(() => expect(row()).toBeTruthy(), SLOW);
    expect(detail()).toBe("widgets#133 · @ana · No progress for 12 min · waiting on git fetch --quiet origin");
    fireEvent.click(within(row()).getByRole("button", { name: /More|⋯|Actions/ }));
    fireEvent.click(await screen.findByRole("menuitem", { name: "Stop" }));
    await waitFor(() => expect(host.calls("stop")).toEqual([[NAME_RUN]]));
  }, 30_000);

  it("shows the progress in the review's header, and once stalled a warning with Stop and Rerun review", async () => {
    vi.useFakeTimers({ toFake: ["Date"], now: NOW });
    const stalled = progress({ stalled_since: ago(11 * 60_000), last_activity_at: ago(11 * 60_000), recoveries: [{ at: ago(30 * 60_000), why: "Connection dropped" }], recoveries_left: 1 });
    const host = openReview(NAME_RUN, {}, { status: runningStatus(stalled, "No progress since 11:49 AM") });
    const warning = await screen.findByRole("alert", {}, SLOW);
    expect(warning).toHaveClass("w-stalled");
    expect(warning).toHaveTextContent(/^No progress for 11 min · Connection dropped · restarted at /);
    // The bar's own Rerun review leaves the warning's alone.
    expect(screen.getAllByRole("button", { name: "Rerun review" })).toHaveLength(1);
    fireEvent.click(within(warning).getByRole("button", { name: "Rerun review" }));
    await waitFor(() => expect(host.calls("rerun")).toEqual([[NAME_RUN]]));
    await waitFor(() => expect(within(warning).getByRole("button", { name: "Stop" })).toBeEnabled(), { timeout: 3_000 });
    fireEvent.click(within(warning).getByRole("button", { name: "Stop" }));
    await waitFor(() => expect(host.calls("stop")).toEqual([[NAME_RUN]]));
  }, 30_000);

  it("shows a review at work's step in the header, with no warning", async () => {
    vi.useFakeTimers({ toFake: ["Date"], now: NOW });
    openReview(NAME_RUN, {}, { status: runningStatus(progress(), "Agent since 11:48 AM") });
    await screen.findByText("Agent · 12 min · last activity 20 s ago", {}, SLOW);
    expect(document.querySelector(".w-stalled")).toBeNull();
  }, 30_000);
});

describe("an answer that stalled", () => {
  const panel = () => screen.queryByRole("complementary", { name: "Ask about this PR" });
  const asking = (p: Progress): Ask => ({
    id: 1, thread: 1, question: "Who calls it?", finding: null, status: "asking", started_at: new Date(Date.now() - 7 * 60_000).toISOString(),
    steps: ["Reading diff.patch", "Connection dropped · the agent is trying again"], progress: p,
  });

  it("says no progress, with Retry, which starts the agent again in its session", async () => {
    const quiet = { ...progress(), stall_minutes: 5, last_activity_at: new Date(Date.now() - 6 * 60_000).toISOString(), stalled_since: new Date(Date.now() - 6 * 60_000).toISOString() };
    const host = openReview(NAME_RUN, { asks: [asking(quiet)] });
    await walkthrough();
    await waitFor(() => expect(panel()).toBeInTheDocument());
    const warning = panel()!.querySelector<HTMLElement>(".ask-stalled")!;
    expect(warning).toHaveTextContent("No progress for 6 min");
    expect(panel()).toHaveTextContent("Connection dropped · the agent is trying again");
    fireEvent.click(within(warning).getByRole("button", { name: "Retry" }));
    await waitFor(() => expect(host.calls("ask")).toEqual([[NAME_RUN, "--resume", "1", "--json"]]));
    await waitFor(() => expect(panel()!.querySelector(".ask-stalled")).toBeNull());
  }, 30_000);

  it("says Offline without Retry while the Mac has no connection", async () => {
    const offline = { ...progress(), offline: true, stalled_since: new Date(Date.now() - 60_000).toISOString() };
    openReview(NAME_RUN, { asks: [asking(offline)] });
    await walkthrough();
    await waitFor(() => expect(panel()).toBeInTheDocument());
    const warning = panel()!.querySelector<HTMLElement>(".ask-stalled")!;
    expect(warning).toHaveTextContent("Offline · will retry when back");
    expect(within(warning).queryByRole("button", { name: "Retry" })).toBeNull();
  }, 30_000);
});
