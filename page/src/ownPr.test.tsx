import { fireEvent as dom, screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { describe, expect, it, vi } from "vitest";
import * as fixtures from "./fixtures";
import type { Submitted } from "./protocol";
import { renderWithFakeHost } from "./test/connect";

// A safe run, whose drafts start as an approval, opened in the Diff view.
const RUN = "20310727T010246Z-101";
const SLOW = { timeout: 15_000 };
const click = (element: Element) => (dom.click(element), flush());
/** What whooper show gives a submit that pushed the fixes and then had the review refused. */
const UNPOSTED = { fixes: { head: "beef0000" }, error: "gh: Unprocessable Entity (HTTP 422)" };
/** The banner that says so, once the review shows. */
const banner = async () => (await screen.findByText("Fixes pushed, review not posted", {}, SLOW)).closest<HTMLElement>(".w-banner")!;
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
    expect(note).toHaveTextContent("Post the review from here, or if you posted it on GitHub yourself, press I posted it.");
    expect(within(submit).getByRole("button", { name: "Submit review" })).toBeDisabled();
  }, 30_000);

  it("posts it with Post review… after Prompting Time's confirmation, as a comment on the user's own PR, and the banner goes", async () => {
    const confirmSubmit = vi.fn().mockResolvedValue(true);
    const host = renderWithFakeHost({ openOnReady: `/reviews/${RUN}`, shown: { [RUN]: { unposted: UNPOSTED, own_pr: true } }, confirmSubmit });
    const note = await banner();
    click(within(note).getByRole("button", { name: "Post review…" }));
    await waitFor(() => expect(confirmSubmit).toHaveBeenCalledOnce(), SLOW);
    expect(confirmSubmit.mock.calls[0][0]).toContain('"event": "COMMENT"');
    expect(confirmSubmit.mock.calls[0][0]).toContain('"commit_id": "beef0000"');
    expect(await screen.findByText("Posted the review on GitHub.", {}, SLOW)).toBeInTheDocument();
    expect(host.calls("post-review")).toEqual([[RUN]]);
    await waitFor(() => expect(screen.queryByText("Fixes pushed, review not posted")).not.toBeInTheDocument(), SLOW);
  }, 30_000);

  it("records I posted it, after which the banner goes and Submit stays locked", async () => {
    const host = renderWithFakeHost({ openOnReady: `/reviews/${RUN}`, shown: { [RUN]: { unposted: UNPOSTED } } });
    const submit = await bar();
    const note = await banner();
    click(within(note).getByRole("button", { name: "I posted it" }));
    expect(await screen.findByText("Recorded that you posted the review on GitHub.", {}, SLOW)).toBeInTheDocument();
    expect(host.calls("mark-posted")).toEqual([[RUN]]);
    await waitFor(() => expect(screen.queryByText("Fixes pushed, review not posted")).not.toBeInTheDocument(), SLOW);
    expect(within(submit).getByRole("button", { name: "Submit review" })).toBeDisabled();
  }, 30_000);

  it("says why on the feedback line when Whooper refuses, and keeps the banner", async () => {
    const why = "whooper-submit: pushed the fixes, but posting the review failed";
    const host = renderWithFakeHost({
      openOnReady: `/reviews/${RUN}`,
      shown: { [RUN]: { unposted: UNPOSTED } },
      confirmSubmit: () => true,
      refuse: (action) => (action === "post-review" || action === "mark-posted" ? why : null),
    });
    const note = await banner();
    click(within(note).getByRole("button", { name: "Post review…" }));
    expect(await screen.findByText(why, { exact: false }, SLOW)).toBeInTheDocument();
    expect(screen.getByText(why, { exact: false }).closest(".w-feedback, [role=alert]")).toHaveTextContent(`Failed: ${why}`);
    expect(host.calls("post-review")).toEqual([[RUN]]);
    expect(screen.getByText("Fixes pushed, review not posted")).toBeInTheDocument();
  }, 30_000);

  it("offers only I posted it once the PR is merged", async () => {
    const status = fixtures.status();
    const reviews = status.reviews.map((review) => (review.run_id === RUN ? { ...review, pr_state: "merged" as const } : review));
    renderWithFakeHost({ openOnReady: `/reviews/${RUN}`, shown: { [RUN]: { unposted: UNPOSTED } }, status: { reviews } });
    const note = await banner();
    expect(within(note).queryByRole("button", { name: "Post review…" })).not.toBeInTheDocument();
    expect(within(note).getByRole("button", { name: "I posted it" })).toBeInTheDocument();
    expect(note).toHaveTextContent("If you posted your review on GitHub yourself, press I posted it.");
  }, 30_000);
});
