import { fireEvent, screen, waitFor, within } from "@testing-library/dom";
import { afterEach, describe, expect, it, vi } from "vitest";
import { approvalReviews, devinApproval, NAME_RUN } from "./fixtures";
import type { Approval, StatusWithReviews } from "./protocol";
import { renderWithFakeHost } from "./test/connect";
import { openReview, SLOW } from "./test/review";

// A review whose agent waits on the user's approval (src/answer.rs), at [agents.<agent>]
// review_level ask or at auto on Devin: the queue's row says so, and the review's header shows the
// request with Approve, Reject, and Guide, which answer it with whooper approval once Prompting Time
// confirms the answer.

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

/** The fixtures' status with NAME_RUN's review running and waiting on the approval. */
const waitingStatus = (waiting: Approval = approval): Partial<StatusWithReviews> => approvalReviews(waiting, NOW);

const row = () => document.querySelector<HTMLElement>(`[data-row="${NAME_RUN}"]`)!;

describe("a review that waits on an approval", () => {
  afterEach(() => vi.useRealTimers());

  it("says so on its Reviewing row, with how long it has waited", async () => {
    vi.useFakeTimers({ toFake: ["Date"], now: NOW });
    renderWithFakeHost({ openOnReady: "/", status: waitingStatus() });
    await waitFor(() => expect(row()).toBeTruthy(), SLOW);
    expect(row().querySelector(".w-row-detail")!.textContent).toBe("widgets#133 · @ana · Waiting on your approval · Run make test · 3 min");
  }, 30_000);

  it("shows the request with Approve, Reject, and Guide, and Approve allows the call once Prompting Time confirms it, and says so in its own word", async () => {
    vi.useFakeTimers({ toFake: ["Date"], now: NOW });
    const confirmApproval = vi.fn().mockResolvedValue(true);
    const host = openReview(NAME_RUN, {}, { status: waitingStatus(), confirmApproval });
    const banner = await screen.findByRole("alert", { name: "The agent asks: Run make test" }, SLOW);
    expect(banner).toHaveTextContent("make test");
    expect(within(banner).getAllByRole("button").map((b) => b.textContent)).toEqual(["Approve", "Reject", "Guide"]);
    fireEvent.click(within(banner).getByRole("button", { name: "Approve" }));
    await waitFor(() => expect(host.calls("answer-approval")).toEqual([[NAME_RUN, "1", "yes-once"]]));
    // The confirmation shows the review, what the agent asks to run, and the answer.
    await waitFor(() => expect(confirmApproval).toHaveBeenCalledTimes(1));
    expect(JSON.parse(confirmApproval.mock.calls[0][0] as string)).toEqual({
      job: NAME_RUN,
      context: "Whooper review: example-org/widgets#133",
      request: "1",
      agent_asks: "Run make test",
      detail: "make test",
      answer: "Yes",
      option_id: "yes-once",
      kind: "allow_once",
    });
    await waitFor(() => expect(screen.queryByRole("alert", { name: "The agent asks: Run make test" })).toBeNull());
    // The line says what the user did in the button's word, not the agent's label for the option.
    expect(await screen.findByText("Approved the call: Run make test.")).toBeInTheDocument();
  }, 30_000);

  it("Reject answers with the reject-once option", async () => {
    vi.useFakeTimers({ toFake: ["Date"], now: NOW });
    const confirmApproval = vi.fn().mockResolvedValue(true);
    const host = openReview(NAME_RUN, {}, { status: waitingStatus(), confirmApproval });
    const banner = await screen.findByRole("alert", { name: "The agent asks: Run make test" }, SLOW);
    fireEvent.click(within(banner).getByRole("button", { name: "Reject" }));
    await waitFor(() => expect(host.calls("answer-approval")).toEqual([[NAME_RUN, "1", "no"]]));
    await waitFor(() => expect(confirmApproval).toHaveBeenCalledTimes(1));
    expect(JSON.parse(confirmApproval.mock.calls[0][0] as string)).toMatchObject({ answer: "No", option_id: "no", kind: "reject_once" });
    await waitFor(() => expect(screen.queryByRole("alert", { name: "The agent asks: Run make test" })).toBeNull());
    expect(await screen.findByText("Rejected the call: Run make test.")).toBeInTheDocument();
  }, 30_000);

  it("Guide sends your text with the reject-once option, and the confirmation shows the text", async () => {
    vi.useFakeTimers({ toFake: ["Date"], now: NOW });
    const confirmApproval = vi.fn().mockResolvedValue(true);
    const host = openReview(NAME_RUN, {}, { status: waitingStatus(), confirmApproval });
    const banner = await screen.findByRole("alert", { name: "The agent asks: Run make test" }, SLOW);
    expect(within(banner).queryByRole("textbox")).toBeNull();
    fireEvent.click(within(banner).getByRole("button", { name: "Guide" }));
    const box = await within(banner).findByRole("textbox", { name: "Your guidance to the agent" });
    const send = within(banner).getByRole("button", { name: "Send guidance" });
    // Nothing to send until there is text.
    expect(send).toBeDisabled();
    fireEvent.input(box, { target: { value: "   " } });
    await Promise.resolve();
    expect(send).toBeDisabled();
    fireEvent.input(box, { target: { value: "Run go test ./pkg/... instead." } });
    await waitFor(() => expect(send).toBeEnabled());
    fireEvent.click(send);
    await waitFor(() =>
      expect(host.calls("answer-approval")).toEqual([[NAME_RUN, "1", "no", "--guide", "Run go test ./pkg/... instead."]]),
    );
    await waitFor(() => expect(confirmApproval).toHaveBeenCalledTimes(1));
    expect(JSON.parse(confirmApproval.mock.calls[0][0] as string)).toEqual({
      job: NAME_RUN,
      context: "Whooper review: example-org/widgets#133",
      request: "1",
      agent_asks: "Run make test",
      detail: "make test",
      answer: "No",
      option_id: "no",
      kind: "reject_once",
      guidance: "Run go test ./pkg/... instead.",
    });
    await waitFor(() => expect(screen.queryByRole("alert", { name: "The agent asks: Run make test" })).toBeNull());
    expect(await screen.findByText("Rejected the call and sent your guidance: Run make test.")).toBeInTheDocument();
  }, 30_000);

  it("offers Devin's allow-once and reject-once options as Approve and Reject, and none that allows the call for the session or always", async () => {
    vi.useFakeTimers({ toFake: ["Date"], now: NOW });
    const confirmApproval = vi.fn().mockResolvedValue(true);
    const devin = devinApproval();
    const host = openReview(NAME_RUN, {}, { status: waitingStatus(devin), confirmApproval });
    const banner = await screen.findByRole("alert", { name: "The agent asks: Ran git, gh, echo" }, SLOW);
    expect(within(banner).getAllByRole("button").map((b) => b.textContent)).toEqual(["Approve", "Reject", "Guide"]);
    expect(banner).not.toHaveTextContent(/always|this session/i);
    fireEvent.click(within(banner).getByRole("button", { name: "Approve" }));
    await waitFor(() => expect(host.calls("answer-approval")).toEqual([[NAME_RUN, devin.id, "allow_once"]]));
  }, 30_000);

  it("offers Reject and Guide alone when the request has no allow-once option", async () => {
    vi.useFakeTimers({ toFake: ["Date"], now: NOW });
    const devin = devinApproval();
    openReview(NAME_RUN, {}, { status: waitingStatus({ ...devin, options: devin.options.filter((o) => o.kind !== "allow_once") }) });
    const banner = await screen.findByRole("alert", { name: "The agent asks: Ran git, gh, echo" }, SLOW);
    expect(within(banner).getAllByRole("button").map((b) => b.textContent)).toEqual(["Reject", "Guide"]);
  }, 30_000);

  it("offers no answer when the request has neither a one-time allow nor a one-time reject", async () => {
    vi.useFakeTimers({ toFake: ["Date"], now: NOW });
    const devin = devinApproval();
    openReview(NAME_RUN, {}, { status: waitingStatus({ ...devin, options: devin.options.filter((o) => o.kind === "allow_always") }) });
    const banner = await screen.findByRole("alert", { name: "The agent asks: Ran git, gh, echo" }, SLOW);
    expect(within(banner).queryAllByRole("button")).toEqual([]);
    expect(banner).not.toHaveTextContent(/always|this session/i);
  }, 30_000);

  it("answers nothing and says nothing failed when the confirmation is cancelled, and the request stays", async () => {
    vi.useFakeTimers({ toFake: ["Date"], now: NOW });
    const confirmApproval = vi.fn().mockResolvedValue(false);
    openReview(NAME_RUN, {}, { status: waitingStatus(), confirmApproval });
    const banner = await screen.findByRole("alert", { name: "The agent asks: Run make test" }, SLOW);
    fireEvent.click(within(banner).getByRole("button", { name: "Approve" }));
    await waitFor(() => expect(confirmApproval).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(within(banner).getByRole("button", { name: "Approve" })).toBeEnabled());
    expect(document.body).not.toHaveTextContent(/Failed|Nothing ran|cancelled/);
    expect(screen.getByRole("alert", { name: "The agent asks: Run make test" })).toBeInTheDocument();
  }, 30_000);
});
