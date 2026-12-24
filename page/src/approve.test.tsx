import { fireEvent as dom, screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { describe, expect, it, vi } from "vitest";
import { RETRY_RUN } from "./fixtures";
import { renderWithFakeHost } from "./test/connect";
import type { FakeHostOptions } from "./fakeHost";

// Solid applies updates in a microtask, so each event is followed by flush() to see its effect.
const click = (element: Element) => (dom.click(element), flush());
// Pierre loads Shiki and a grammar before it draws a diff.
const SLOW = { timeout: 15_000 };

const UPLOAD = "feat(upload): retry uploads with a policy";
const CACHE = "refactor(cache): separate the cache configuration";
const FAILED = "keep only shared types in domain";

const list = (name: string) => screen.findByRole("list", { name }, SLOW);
const tabBody = () => document.querySelector<HTMLElement>(".w-tab-body")!;
const back = () => screen.queryByRole("button", { name: "Back to the list" });
/** A row, with its title and detail line. */
const rowOf = (title: string) => rowOpen(title).closest<HTMLElement>("[data-row]")!;
/** A row's button, which opens its review. */
const rowOpen = (title: string) =>
  [...document.querySelectorAll<HTMLElement>(".w-row-open")].find((button) => button.querySelector(".w-row-title")?.textContent === title)!;

/** A promise and what settles it, as GitHub's answer to the posted review. */
function deferred() {
  let resolve!: () => void;
  let reject!: (error: Error) => void;
  const promise = new Promise<void>((yes, no) => {
    resolve = yes;
    reject = no;
  });
  return { promise, resolve, reject };
}

/**
 * Opens the Reviews tab, leaves it as a user would before opening a review: a section folded, the
 * span widened, a row checked, and the list scrolled down; then opens the retry review from its row,
 * whose walkthrough's decision bar approves it, and presses Submit review.
 */
async function approveFromTheList(options: FakeHostOptions) {
  const host = renderWithFakeHost({ openOnReady: "/", ...options });
  await list("Ready to approve");
  click(screen.getByRole("button", { name: "Reviewing · 1" }));
  click(screen.getByRole("button", { name: "Today" }));
  click(await screen.findByRole("menuitemradio", { name: "Last 7 days" }));
  // The lists read again for the wider span.
  await screen.findByRole("button", { name: "Last 7 days" });
  await waitFor(() => expect(rowOpen(UPLOAD)).toBeDefined(), SLOW);
  click(screen.getByRole("checkbox", { name: `Select ${FAILED}` }));
  tabBody().scrollTop = 120;
  dom.scroll(tabBody());

  click(rowOpen(UPLOAD));
  click(await screen.findByRole("button", { name: /^Decide / }, SLOW));
  const bar = screen.getByRole("group", { name: "Your decision" });
  expect(within(bar).getByRole("radio", { name: "Approve" })).toBeChecked();
  await waitFor(() => expect(within(bar).getByRole("button", { name: "Submit review" })).toBeEnabled(), { timeout: 2_000 });
  click(within(bar).getByRole("button", { name: "Submit review" }));
  return host;
}

/** The list is as the user left it: the fold, the span, the checked row, and the scroll. */
function expectTheListAsLeft() {
  expect(screen.getByRole("button", { name: "Reviewing · 1" })).toHaveAttribute("aria-expanded", "false");
  expect(screen.getByRole("button", { name: "Last 7 days" })).toBeInTheDocument();
  expect(screen.getByRole("checkbox", { name: `Select ${FAILED}` })).toBeChecked();
  expect(tabBody().scrollTop).toBe(120);
}

describe("an approval", () => {
  it("goes back to the list once confirmed, which says it posts and then that it approved, as the list was, with the focus on the next row", async () => {
    const github = deferred();
    const host = await approveFromTheList({ confirmSubmit: () => true, post: () => github.promise });
    // whooper-submit claimed submit.json and posts: the page is back on the list already.
    expect(await screen.findByText("Posting approval for example-org/widgets#131…", {}, SLOW)).toBeInTheDocument();
    expect(back()).not.toBeInTheDocument();
    await list("Ready to approve");
    expectTheListAsLeft();
    // The focus is on the row after the approved one, ready for j, k, or Enter.
    expect(document.activeElement).toBe(rowOpen(CACHE));
    expect(document.querySelector("[data-selected] .w-row-title")?.textContent).toBe(CACHE);

    github.resolve();
    expect(await screen.findByText("Approved example-org/widgets#131.")).toBeInTheDocument();
    expect(screen.queryByText(/Posting approval/)).not.toBeInTheDocument();
    expect(host.calls("submit")).toEqual([[RETRY_RUN]]);
    // The list reads again, so the approved review moves to Done; the rest stays.
    await waitFor(() => expect(rowOpen(UPLOAD).closest("[data-section]")).toHaveAttribute("data-section", "done"));
    expectTheListAsLeft();
    expect(document.activeElement).toBe(rowOpen(CACHE));
  }, 30_000);

  it("leaves its row in the list saying it sends, until it posted", async () => {
    const github = deferred();
    await approveFromTheList({ confirmSubmit: () => true, post: () => github.promise });
    await list("Ready to approve");
    await waitFor(() => expect(rowOf(UPLOAD)).toHaveTextContent("Sending…"), SLOW);
    // Every other button works again while it posts, so the user can go on to the next review.
    await waitFor(() => expect(screen.getByRole("button", { name: "Pause" })).toBeEnabled(), { timeout: 3_000 });
    github.resolve();
    expect(await screen.findByText("Approved example-org/widgets#131.")).toBeInTheDocument();
    expect(rowOf(UPLOAD)).not.toHaveTextContent("Sending…");
  }, 30_000);

  it("comes back, with why posting failed and the drafts as they were, when posting fails after the user confirmed", async () => {
    const github = deferred();
    const host = await approveFromTheList({ confirmSubmit: () => true, post: () => github.promise });
    expect(await screen.findByText("Posting approval for example-org/widgets#131…", {}, SLOW)).toBeInTheDocument();
    expect(back()).not.toBeInTheDocument();
    github.reject(new Error("gh: HTTP 502"));
    // The review opens again where the user left it, saying why, with the approval still chosen.
    const bar = await screen.findByRole("group", { name: "Your decision" }, SLOW);
    expect(await within(bar).findByRole("alert")).toHaveTextContent(/whooper-submit: posting failed; .*gh: HTTP 502/s);
    expect(within(bar).getByRole("radio", { name: "Approve" })).toBeChecked();
    expect(back()).toBeInTheDocument();
    expect(host.calls("draft").filter((args) => args.length > 2)).toEqual([]);

    // Back on the list, its row is as it was, and the list's word on the approval is gone.
    click(back()!);
    await list("Ready to approve");
    expect(rowOf(UPLOAD)).not.toHaveTextContent("Sending…");
    expect(rowOf(UPLOAD).closest("[data-section]")).toHaveAttribute("data-section", "ready");
    expect(screen.queryByText(/Posting approval|Approved/)).not.toBeInTheDocument();
    expectTheListAsLeft();
  }, 30_000);

  it("says why in red on the list, with its row back, when posting fails after the user moved on to another review", async () => {
    const github = deferred();
    await approveFromTheList({ confirmSubmit: () => true, post: () => github.promise });
    expect(await screen.findByText("Posting approval for example-org/widgets#131…", {}, SLOW)).toBeInTheDocument();
    click(await waitFor(() => rowOpen(CACHE)));
    await waitFor(() => expect(back()).toBeInTheDocument());
    const route = document.location.href;
    github.reject(new Error("gh: HTTP 502"));
    // The other review stays open.
    await new Promise((resolve) => setTimeout(resolve, 300));
    expect(document.location.href).toBe(route);
    expect(screen.getByRole("heading", { name: CACHE })).toBeInTheDocument();
    click(back()!);
    const failed = await screen.findByRole("alert", {}, SLOW);
    expect(failed).toHaveTextContent(/Failed: whooper-submit: posting failed; .*gh: HTTP 502$/s);
    expect(failed.closest("[data-failed]")?.querySelector("strong")).toHaveTextContent("Failed:");
    expect(rowOf(UPLOAD)).not.toHaveTextContent("Sending…");
  }, 30_000);

  it("stays on the review, saying nothing of it, when the confirmation is cancelled", async () => {
    const confirmSubmit = vi.fn().mockResolvedValue(false);
    const host = await approveFromTheList({ confirmSubmit });
    const bar = screen.getByRole("group", { name: "Your decision" });
    await waitFor(() => expect(confirmSubmit).toHaveBeenCalledOnce());
    await waitFor(() => expect(within(bar).getByRole("button", { name: "Submit review" })).toBeEnabled(), SLOW);
    expect(within(bar).queryByRole("alert")).not.toBeInTheDocument();
    expect(back()).toBeInTheDocument();
    expect(host.calls("submit")).toEqual([[RETRY_RUN]]);

    // Back to the list keeps the list as it was too, with no word of an approval.
    click(back()!);
    await list("Ready to approve");
    expectTheListAsLeft();
    expect(screen.queryByText(/Approved|Posting approval/)).not.toBeInTheDocument();
    expect(rowOf(UPLOAD)).not.toHaveTextContent("Sending…");
  }, 30_000);
});

describe("a comment review", () => {
  it("goes back to the list once confirmed too, which says it posts and then that it posted", async () => {
    const github = deferred();
    const host = renderWithFakeHost({ openOnReady: "/", confirmSubmit: () => true, post: () => github.promise });
    await list("Ready to approve");
    click(rowOpen(UPLOAD));
    click(await screen.findByRole("button", { name: /^Decide / }, SLOW));
    const bar = screen.getByRole("group", { name: "Your decision" });
    click(within(bar).getByRole("radio", { name: "Comment" }));
    await waitFor(() => expect(host.calls("draft").filter((args) => args.length > 1)).toEqual([[RETRY_RUN, "comment"]]));
    await waitFor(() => expect(within(bar).getByRole("button", { name: "Submit review" })).toBeEnabled(), { timeout: 2_000 });
    click(within(bar).getByRole("button", { name: "Submit review" }));

    expect(await screen.findByText("Posting review for example-org/widgets#131…", {}, SLOW)).toBeInTheDocument();
    expect(back()).not.toBeInTheDocument();
    await waitFor(() => expect(rowOf(UPLOAD)).toHaveTextContent("Sending…"), SLOW);
    github.resolve();
    expect(await screen.findByText("Posted review for example-org/widgets#131.")).toBeInTheDocument();
    expect(host.calls("submit")).toEqual([[RETRY_RUN]]);
    await waitFor(() => expect(rowOf(UPLOAD)).not.toHaveTextContent("Sending…"));
  }, 30_000);
});
