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

  it("says why in red on the list when posting fails after the user confirmed", async () => {
    await approveFromTheList({ confirmSubmit: () => true, post: () => Promise.reject(new Error("gh: HTTP 502")) });
    const failed = await screen.findByRole("alert", {}, SLOW);
    expect(failed).toHaveTextContent(/^Failed: whooper-submit: posting failed; .*gh: HTTP 502$/s);
    expect(failed.querySelector(".w-failed")).toHaveTextContent("Failed:");
    expect(back()).not.toBeInTheDocument();
    expectTheListAsLeft();
  }, 30_000);

  it("stays on the review, with the error there, when the confirmation is cancelled", async () => {
    const confirmSubmit = vi.fn().mockResolvedValue(false);
    const host = await approveFromTheList({ confirmSubmit });
    const bar = screen.getByRole("group", { name: "Your decision" });
    expect(await within(bar).findByRole("alert")).toHaveTextContent("Nothing ran: the confirmation was cancelled.");
    expect(back()).toBeInTheDocument();
    expect(confirmSubmit).toHaveBeenCalledOnce();
    expect(host.calls("submit")).toEqual([[RETRY_RUN]]);

    // Back to the list keeps the list as it was too, with no word of an approval.
    click(back()!);
    await list("Ready to approve");
    expectTheListAsLeft();
    expect(screen.queryByText(/Approved|Posting approval/)).not.toBeInTheDocument();
  }, 30_000);
});
