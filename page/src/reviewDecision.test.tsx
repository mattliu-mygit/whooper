import { fireEvent as dom, screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { describe, expect, it, vi } from "vitest";
import type { DecisionChange, Submitted } from "./protocol";
import type { FakeHostOptions } from "./fakeHost";
import { renderWithFakeHost } from "./test/connect";

// A review whose submit posted review 7001 at REVIEWED, opened in the Diff view.
const RUN = "20310727T010246Z-101";
const URL = "https://github.com/example-org/widgets/pull/101#pullrequestreview-7001";
const REVIEWED = "c0ffee0000001111";
const NEWER = "beef00002222abcd";

const fireEvent = {
  click: (element: Element) => (dom.click(element), flush()),
  input: (element: Element, init: object) => (dom.input(element, init), flush()),
  keyDown: (element: Element, init: object) => (dom.keyDown(element, init), flush()),
};
const SLOW = { timeout: 15_000 };

const posted = (event: "APPROVE" | "COMMENT", decision_changes: DecisionChange[] = []): Submitted => ({
  status: "posted",
  request: { event, body: "Looks good.", commit_id: REVIEWED },
  response: { id: 7001, html_url: URL, submitted_at: "2031-07-27T15:00:00-07:00" },
  decision_changes,
});

function open(submitted: Submitted, options: FakeHostOptions = {}) {
  return renderWithFakeHost({ openOnReady: `/reviews/${RUN}`, shown: { [RUN]: { submitted } }, ...options });
}

const region = () => screen.findByRole("region", { name: "Your review on GitHub" }, SLOW);
/** The request Prompting Time's confirmation showed for the nth change. */
const confirmed = (confirm: ReturnType<typeof vi.fn>, n = 0) => JSON.parse(confirm.mock.calls[n][0] as string);
// After an action, the page holds its buttons for HOLD_MS.
const enabled = (find: () => HTMLElement) =>
  waitFor(
    () => {
      const button = find();
      expect(button).toBeEnabled();
      return button;
    },
    { timeout: 2_000 },
  );

describe("the posted review's decision", () => {
  it("approves a comment review at the PR's head after the confirmation, warning that it is not the reviewed commit, and shows the change", async () => {
    const confirmDecision = vi.fn().mockResolvedValue(true);
    const host = open(posted("COMMENT"), { confirmDecision, prHead: () => NEWER });
    const section = await region();
    expect(section).toHaveTextContent("Your review on GitHub · Commented");
    expect(within(section).queryByRole("button", { name: "Withdraw approval" })).not.toBeInTheDocument();
    fireEvent.click(await enabled(() => within(section).getByRole("button", { name: "Approve" })));

    const form = await within(section).findByRole("group", { name: "Approve the PR" }, SLOW);
    expect(host.calls("review-decision")).toEqual([[RUN]]);
    expect(within(form).getByRole("note")).toHaveTextContent(
      "Approves the PR at beef000, its head now, which is not c0ffee0, the commit your review was on. Look at the commits since before you approve.",
    );
    const box = within(form).getByRole("textbox", { name: "Approval message" });
    fireEvent.input(box, { target: { value: "LGTM after the fix." } });
    fireEvent.keyDown(box, { key: "Enter", metaKey: true });
    expect(await within(section).findByText("Approved on GitHub at beef000.", {}, SLOW)).toBeInTheDocument();
    // The page passes the head it showed and the message; Prompting Time adds --print and --expect.
    expect(host.calls("approve-review")).toEqual([[RUN, "--head", NEWER, "--message", "LGTM after the fix."]]);
    expect(confirmed(confirmDecision).review).toEqual({ commit_id: NEWER, event: "APPROVE", body: "LGTM after the fix." });

    await waitFor(() => expect(section).toHaveTextContent("Your review on GitHub · Approved"));
    const history = within(section).getByRole("list", { name: "Decision history" });
    expect(history).toHaveTextContent(/Commented (at|on) .* on c0ffee0/);
    expect(history).toHaveTextContent(/Approved (at|on) .* on beef000 · Open on GitHub/);
    expect(history).toHaveTextContent("LGTM after the fix.");
    expect(await enabled(() => within(section).getByRole("button", { name: "Withdraw approval" }))).toBeInTheDocument();
    expect(within(section).queryByRole("button", { name: "Approve" })).not.toBeInTheDocument();
  }, 30_000);

  it("says plainly that it approves the reviewed commit, sends no message when none is written, and stays open when the confirmation is cancelled", async () => {
    const confirmDecision = vi.fn().mockResolvedValue(false);
    const host = open(posted("COMMENT"), { confirmDecision });
    const section = await region();
    fireEvent.click(await enabled(() => within(section).getByRole("button", { name: "Approve" })));
    const form = await within(section).findByRole("group", { name: "Approve the PR" }, SLOW);
    expect(form).toHaveTextContent("Approves the PR at c0ffee0, the commit your review was on.");
    expect(within(form).queryByRole("note")).not.toBeInTheDocument();
    fireEvent.click(within(form).getByRole("button", { name: "Approve on GitHub" }));
    await waitFor(() => expect(confirmDecision).toHaveBeenCalledOnce());
    expect(host.calls("approve-review")).toEqual([[RUN, "--head", REVIEWED]]);
    await waitFor(() => expect(within(form).getByRole("button", { name: "Approve on GitHub" })).toBeInTheDocument());
    expect(section).toHaveTextContent("Your review on GitHub · Commented");
    // Esc closes the form.
    fireEvent.keyDown(within(form).getByRole("textbox", { name: "Approval message" }), { key: "Escape" });
    expect(within(section).queryByRole("group", { name: "Approve the PR" })).not.toBeInTheDocument();
  }, 30_000);

  it("shows the new head and approves nothing when the PR's head moved after the page read it", async () => {
    const confirmDecision = vi.fn().mockResolvedValue(true);
    let head = REVIEWED;
    const host = open(posted("COMMENT"), { confirmDecision, prHead: () => head });
    const section = await region();
    fireEvent.click(await enabled(() => within(section).getByRole("button", { name: "Approve" })));
    const form = await within(section).findByRole("group", { name: "Approve the PR" }, SLOW);
    head = NEWER;
    fireEvent.click(within(form).getByRole("button", { name: "Approve on GitHub" }));
    expect(await within(section).findByText(/The PR's head moved while you looked, from c0ffee0 to beef000. Nothing was approved./, {}, SLOW)).toBeInTheDocument();
    expect(confirmDecision).not.toHaveBeenCalled();
    expect(within(section).getByRole("note")).toHaveTextContent("Approves the PR at beef000, its head now");
    fireEvent.click(await enabled(() => within(section).getByRole("button", { name: "Approve on GitHub" })));
    expect(await within(section).findByText("Approved on GitHub at beef000.", {}, SLOW)).toBeInTheDocument();
    expect(host.calls("approve-review").at(-1)).toEqual([RUN, "--head", NEWER]);
  }, 30_000);

  it("withdraws an approval by dismissing it after the confirmation, with the message GitHub requires, and says so", async () => {
    const confirmDecision = vi.fn().mockResolvedValue(true);
    const host = open(posted("APPROVE"), { confirmDecision });
    const section = await region();
    expect(section).toHaveTextContent("Your review on GitHub · Approved");
    fireEvent.click(await enabled(() => within(section).getByRole("button", { name: "Withdraw approval" })));
    const form = await within(section).findByRole("group", { name: "Withdraw approval" }, SLOW);
    // It needs no read of GitHub first.
    expect(host.calls("review-decision")).toEqual([]);
    expect(form).toHaveTextContent("GitHub requires a message.");
    const withdraw = within(form).getByRole("button", { name: "Withdraw approval" });
    expect(withdraw).toBeDisabled();
    fireEvent.input(within(form).getByRole("textbox", { name: "Why you withdraw the approval" }), { target: { value: "Found a bug in the retry." } });
    fireEvent.click(within(form).getByRole("button", { name: "Withdraw approval" }));
    expect(await within(section).findByText(`Dismissed your approval on GitHub.`, {}, SLOW)).toBeInTheDocument();
    expect(host.calls("withdraw-approval")).toEqual([[RUN, "--message", "Found a bug in the retry."]]);
    expect(confirmed(confirmDecision).dismiss).toEqual({ review_id: 7001, url: URL, message: "Found a bug in the retry." });

    await waitFor(() => expect(section).toHaveTextContent("Your review on GitHub · Approval withdrawn"));
    expect(within(section).getByRole("list", { name: "Decision history" })).toHaveTextContent(/Withdrew the approval (at|on) .*: dismissed it on GitHub/);
    // GitHub won't edit a dismissed review's message, and Approve is offered again.
    expect(within(section).queryByRole("button", { name: "Edit message" })).not.toBeInTheDocument();
    expect(await enabled(() => within(section).getByRole("button", { name: "Approve" }))).toBeInTheDocument();
  }, 30_000);

  it("says Whooper requested changes instead when GitHub refused to dismiss the approval", async () => {
    const confirmDecision = vi.fn().mockResolvedValue(true);
    open(posted("APPROVE"), { confirmDecision, dismissRefused: "HTTP 403: Must have admin rights to Repository." });
    const section = await region();
    fireEvent.click(await enabled(() => within(section).getByRole("button", { name: "Withdraw approval" })));
    const form = await within(section).findByRole("group", { name: "Withdraw approval" }, SLOW);
    const box = within(form).getByRole("textbox", { name: "Why you withdraw the approval" });
    fireEvent.input(box, { target: { value: "Found a bug." } });
    fireEvent.keyDown(box, { key: "Enter", metaKey: true });
    expect(
      await within(section).findByText(
        "GitHub refused to dismiss your approval (HTTP 403: Must have admin rights to Repository.), so Whooper requested changes instead, which replaces the approval.",
        {},
        SLOW,
      ),
    ).toBeInTheDocument();
    expect(confirmed(confirmDecision).if_github_refuses).toEqual({ commit_id: REVIEWED, event: "REQUEST_CHANGES", body: "Found a bug." });
    await waitFor(() => expect(section).toHaveTextContent("Your review on GitHub · Changes requested"));
    expect(within(section).getByRole("list", { name: "Decision history" })).toHaveTextContent(
      /Withdrew the approval (at|on) .*: GitHub refused to dismiss it \(HTTP 403: Must have admin rights to Repository.\), so Whooper requested changes, which replaces it · Open on GitHub/,
    );
    // The review submit posted was not dismissed, so its message can still be edited.
    expect(within(section).getByRole("button", { name: "Edit message" })).toBeInTheDocument();
    expect(within(section).getByRole("button", { name: "Approve" })).toBeInTheDocument();
  }, 30_000);
});
