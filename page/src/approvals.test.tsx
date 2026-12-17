import { fireEvent, screen, waitFor, within } from "@testing-library/dom";
import { afterEach, describe, expect, it, vi } from "vitest";
import { NAME_RUN, status as fixtureStatus } from "./fixtures";
import type { Approval, Progress, WhooperStatus } from "./protocol";
import { renderWithFakeHost } from "./test/connect";
import { openReview, SLOW } from "./test/review";

// A review at [agents.<agent>] review_level ask whose agent waits on the user's approval
// (src/approvals.rs): the queue's row says so, and the review's header shows the request with its
// options, whose buttons answer it with whooper approval.

const NOW = new Date("2031-07-27T03:10:00Z");
const ago = (ms: number) => new Date(NOW.getTime() - ms).toISOString();

const approval: Approval = {
  id: "1",
  title: "Run make test",
  detail: "make test",
  options: [
    { option_id: "no", label: "No", kind: "reject_once" },
    { option_id: "yes-once", label: "Yes", kind: "allow_once" },
  ],
  asked_at: ago(3 * 60_000),
};

const progress: Progress = {
  phase: "agent",
  label: "Agent",
  phase_started_at: ago(12 * 60_000),
  command: null,
  last_activity_at: ago(1_000),
  stall_minutes: 10,
  stalled_since: null,
  offline: false,
  recoveries: [],
  recoveries_left: 2,
  approvals: [approval],
};

/** The fixtures' status with NAME_RUN's review running and waiting on the approval. */
function waitingStatus(): Partial<WhooperStatus> {
  const base = fixtureStatus();
  const words = "Waiting on your approval since 11:58 AM · Run make test";
  return {
    reviews: base.reviews.map((r) =>
      r.run_id === NAME_RUN ? { ...r, outcome: "running", ended_at: null, needs_you: false, verdict: null, findings: 0, progress } : r,
    ),
    items: base.items.map((item) =>
      item.id === NAME_RUN
        ? { ...item, group: "reviewing", dot: "attention", detail: `widgets#133 · @ana · ${words}`, progress_words: words, actions: ["skip"] }
        : item,
    ),
  };
}

const row = () => document.querySelector<HTMLElement>(`[data-row="${NAME_RUN}"]`)!;

describe("a review that waits on an approval", () => {
  afterEach(() => vi.useRealTimers());

  it("says so on its Reviewing row, with how long it has waited", async () => {
    vi.useFakeTimers({ toFake: ["Date"], now: NOW });
    renderWithFakeHost({ openOnReady: "/", status: waitingStatus() });
    await waitFor(() => expect(row()).toBeTruthy(), SLOW);
    expect(row().querySelector(".w-row-detail")!.textContent).toBe("widgets#133 · @ana · Waiting on your approval · Run make test · 3 min");
  }, 30_000);

  it("shows the request and its options in the review's header, and an option answers it once Prompting Time confirms it", async () => {
    vi.useFakeTimers({ toFake: ["Date"], now: NOW });
    const confirmApproval = vi.fn().mockResolvedValue(true);
    const host = openReview(NAME_RUN, {}, { status: waitingStatus(), confirmApproval });
    const banner = await screen.findByRole("alert", { name: "The agent asks: Run make test" }, SLOW);
    expect(banner).toHaveTextContent("make test");
    expect(within(banner).getByRole("button", { name: "No" })).toBeInTheDocument();
    fireEvent.click(within(banner).getByRole("button", { name: "Yes" }));
    await waitFor(() => expect(host.calls("answer-approval")).toEqual([[NAME_RUN, "1", "yes-once"]]));
    // The confirmation shows the review, what the agent asks to run, and the answer.
    await waitFor(() => expect(confirmApproval).toHaveBeenCalledTimes(1));
    expect(JSON.parse(confirmApproval.mock.calls[0][0] as string)).toEqual({
      review: "example-org/widgets#133",
      run_id: NAME_RUN,
      agent_asks: "Run make test",
      detail: "make test",
      answer: "Yes",
      option_id: "yes-once",
      kind: "allow_once",
    });
    await waitFor(() => expect(screen.queryByRole("alert", { name: "The agent asks: Run make test" })).toBeNull());
  }, 30_000);

  it("answers nothing when the confirmation is cancelled, and the request stays", async () => {
    vi.useFakeTimers({ toFake: ["Date"], now: NOW });
    const confirmApproval = vi.fn().mockResolvedValue(false);
    openReview(NAME_RUN, {}, { status: waitingStatus(), confirmApproval });
    const banner = await screen.findByRole("alert", { name: "The agent asks: Run make test" }, SLOW);
    fireEvent.click(within(banner).getByRole("button", { name: "Yes" }));
    await waitFor(() => expect(confirmApproval).toHaveBeenCalledTimes(1));
    expect(await screen.findByText(/Nothing ran: the confirmation was cancelled\./)).toBeInTheDocument();
    expect(screen.getByRole("alert", { name: "The agent asks: Run make test" })).toBeInTheDocument();
  }, 30_000);
});
