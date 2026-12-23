import { fireEvent as dom, screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { describe, expect, it, vi } from "vitest";
import type { Submitted } from "./protocol";
import { renderWithFakeHost } from "./test/connect";

// A safe run, whose drafts start as an approval, opened in the Diff view.
const RUN = "20310727T010246Z-101";
const SLOW = { timeout: 15_000 };
const click = (element: Element) => (dom.click(element), flush());
const bar = async () => {
  await screen.findByRole("heading", { name: "refactor(cache): separate the cache configuration" }, SLOW);
  return screen.getByRole("region", { name: "Submit review" });
};

describe("the user's own PR", () => {
  it("offers Comment and no Approve, and submits a safe run's approval as a comment", async () => {
    const confirmSubmit = vi.fn().mockResolvedValue(true);
    const host = renderWithFakeHost({ openOnReady: `/reviews/${RUN}`, shown: { [RUN]: { own_pr: true } }, confirmSubmit });
    const submit = await bar();
    expect(within(submit).queryByRole("radio", { name: "Approve" })).not.toBeInTheDocument();
    expect(within(submit).getByRole("radio", { name: "Comment" })).toBeChecked();
    expect(submit).toHaveTextContent("GitHub doesn't let you approve your own PR.");
    expect(within(submit).getByRole("textbox", { name: "Review message" })).toHaveAttribute("placeholder", "Message (optional)");

    const button = within(submit).getByRole("button", { name: "Submit review" });
    await waitFor(() => expect(button).toBeEnabled(), { timeout: 2_000 });
    click(button);
    await waitFor(() => expect(confirmSubmit).toHaveBeenCalledOnce(), SLOW);
    expect(host.calls("draft").filter((args) => args.length > 1)).toEqual([[RUN, "comment"]]);
    expect(confirmSubmit.mock.calls[0][0]).toContain('"event": "COMMENT"');
  }, 30_000);

  it("offers no Approve on a posted comment review either", async () => {
    const submitted: Submitted = {
      status: "posted",
      request: { event: "COMMENT", body: "Looks good.", commit_id: "c0ffee0000001111" },
      response: { id: 7001, html_url: "https://github.com/example-org/widgets/pull/101#pullrequestreview-7001" },
    };
    renderWithFakeHost({ openOnReady: `/reviews/${RUN}`, shown: { [RUN]: { submitted, own_pr: true } } });
    const section = await screen.findByRole("region", { name: "Your review on GitHub" }, SLOW);
    expect(within(section).getByRole("button", { name: "Edit message" })).toBeInTheDocument();
    expect(within(section).queryByRole("button", { name: "Approve" })).not.toBeInTheDocument();
  }, 30_000);
});

describe("a submit that pushed its fixes and then failed to post", () => {
  it("says so with GitHub's answer and what to do, and takes no submit", async () => {
    const error = 'gh: Unprocessable Entity (HTTP 422)\n{"message":"Unprocessable Entity","errors":["Can not approve your own pull request"]}';
    renderWithFakeHost({ openOnReady: `/reviews/${RUN}`, shown: { [RUN]: { unposted: { fixes: { head: "beef0000" }, error } } } });
    const submit = await bar();
    const banner = await screen.findByText("Fixes pushed, review not posted", {}, SLOW);
    const note = banner.closest<HTMLElement>(".w-banner")!;
    expect(note).toHaveAttribute("role", "alert");
    expect(note).toHaveTextContent("Whooper pushed the fixes to the PR's branch, then GitHub refused the review:");
    expect(note.querySelector("pre")).toHaveTextContent("Can not approve your own pull request");
    expect(note).toHaveTextContent("Post your review on GitHub by hand, then mark this review done from the list.");
    expect(within(submit).getByRole("button", { name: "Submit review" })).toBeDisabled();
  }, 30_000);
});
