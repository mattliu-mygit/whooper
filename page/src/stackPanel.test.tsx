import { fireEvent as dom, screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { describe, expect, it } from "vitest";
import { NAME_RUN, ownStack, RETRY_RUN } from "./fixtures";
import { renderWithFakeHost } from "./test/connect";

// A stack's panel, on the fake host's own widgets reviews as one stack of five onto main, bottom
// first: 101 ready, 107 needs a look, 120 under review, 131 and 133 ready.

const click = (element: Element, init: object = {}) => (dom.click(element, init), flush());
const press = (key: string, init: object = {}) => (dom.keyDown(document.activeElement ?? document.body, { key, ...init }), flush());
/** Lets the panel's focus land, which waits for the next frame. */
const frame = () => new Promise((resolve) => requestAnimationFrame(() => resolve(undefined))).then(() => flush());

const STACK = "Stack · 5 PRs · main";
const panel = () => screen.queryByRole("complementary", { name: STACK });
/** The stack's header in section id of the list: the words that open the panel. */
const header = (section: string) => document.querySelector<HTMLElement>(`[data-section="${section}"] [data-stack="example-org/widgets#101"] .w-stack-open`)!;
const members = () => [...panel()!.querySelectorAll<HTMLElement>(".stack-member")];
const titleOf = (member: HTMLElement) => member.querySelector(".stack-member-open")!.textContent;
const marked = () => panel()!.querySelector<HTMLElement>("[data-current]");
const said = (text: string | RegExp) => waitFor(() => expect(within(panel()!).getByRole("status")).toHaveTextContent(text));

async function openList() {
  const host = renderWithFakeHost({ openOnReady: "/", status: ownStack() });
  await screen.findByRole("list", { name: "Ready to approve" });
  return host;
}

describe("a stack's panel", () => {
  it("says a re-review's drafts that still apply beside its new findings", async () => {
    const status = ownStack();
    const review = status.reviews.find((r) => r.pr === 107)!;
    review.findings = 0;
    review.carried_drafts = 8;
    renderWithFakeHost({ openOnReady: "/", status });
    await screen.findByRole("list", { name: "Ready to approve" });
    click(header("look"));
    expect(members()[1].querySelector(".stack-member-meta")).toHaveTextContent(/^Needs a look · @jordan · \+78 −1 · 2 files · 0 new findings · 8 drafts still apply · widgets#107$/);
  });

  it("opens from a stack's header with the whole stack, bottom first, and Esc closes it", async () => {
    await openList();
    click(header("look"));
    expect(panel()).toBeInTheDocument();
    expect(header("look")).toHaveAttribute("aria-expanded", "true");
    // Every PR of the stack, whichever section holds it, with its place, status, and what its review says.
    expect(members().map((m) => m.querySelector(".stack-member-place")!.textContent)).toEqual(["1 of 5", "2 of 5", "3 of 5", "4 of 5", "5 of 5"]);
    expect(members().map(titleOf)).toEqual([
      "refactor(cache): separate the cache configuration",
      "fix(store): make writers honor version constraints",
      "feat(api): page the orders list",
      "feat(upload): retry uploads with a policy",
      "feat(projects): check names before they name a bucket",
    ]);
    expect(members()[1].querySelector(".stack-member-meta")).toHaveTextContent(/^Needs a look · @jordan · \+78 −1 · 2 files · 2 draft comments · widgets#107$/);
    expect(members()[1].querySelector(".stack-member-reason")).toHaveTextContent("ran the store tests · finding 1 needs the author");
    // A review under way has no draft comments or reason yet.
    expect(members()[2].querySelector(".stack-member-meta")).toHaveTextContent(/^Reviewing · @casey · \+212 −18 · 6 files · widgets#120$/);
    expect(members()[2].querySelector(".stack-member-reason")).toBeNull();
    // On the list, no PR is marked as the open review.
    expect(marked()).toBeNull();
    await frame();
    expect(document.activeElement).toHaveTextContent("refactor(cache): separate the cache configuration");
    press("Escape");
    expect(panel()).toBeNull();
    expect(document.activeElement).toBe(header("look"));
    // The header's words open it again, and close it.
    click(header("ready"));
    expect(panel()).toBeInTheDocument();
    click(header("ready"));
    expect(panel()).toBeNull();
  });

  it("stays open while the user opens one review of the stack after another, marking the open one", async () => {
    await openList();
    click(header("ready"));
    click(within(members()[3]).getByRole("button", { name: "feat(upload): retry uploads with a policy" }));
    await screen.findByRole("button", { name: "Back to the list" });
    expect(panel()).toBeInTheDocument();
    expect(marked()).toBe(members()[3]);
    expect(marked()).toHaveAttribute("aria-current", "true");
    click(within(members()[4]).getByRole("button", { name: "feat(projects): check names before they name a bucket" }));
    await waitFor(() => expect(marked()).toBe(members()[4]));
    expect(screen.getByRole("button", { name: "Stack · 5 of 5" })).toHaveAttribute("aria-expanded", "true");
  });

  it("moves through the stack with j and k and opens the PR with Enter", async () => {
    await openList();
    // The list's own selection, which j and k in the panel leave alone.
    press("j");
    const selected = document.querySelector("[data-selected]");
    click(header("look"));
    await frame();
    const focused = () => document.activeElement!.textContent;
    press("j");
    expect(focused()).toBe("fix(store): make writers honor version constraints");
    press("j");
    press("j");
    press("j");
    expect(focused()).toBe("feat(projects): check names before they name a bucket");
    // Around from the last.
    press("j");
    expect(focused()).toBe("refactor(cache): separate the cache configuration");
    press("k");
    press("k");
    expect(focused()).toBe("feat(upload): retry uploads with a policy");
    expect(document.querySelector("[data-selected]")).toBe(selected);
    // Enter on a PR's title opens its review, as a click does.
    dom.click(document.activeElement!);
    flush();
    await screen.findByRole("button", { name: "Back to the list" });
    await waitFor(() => expect(marked()).toBe(members()[3]));
    expect(document.activeElement).toBe(members()[3].querySelector(".stack-member-open"));
    press("k");
    expect(focused()).toBe("feat(api): page the orders list");
  });

  it("opens from the open review's Stack chip, on its PR, and closes the Ask panel", async () => {
    renderWithFakeHost({ openOnReady: `/reviews/${RETRY_RUN}`, status: ownStack() });
    const chip = await screen.findByRole("button", { name: "Stack · 4 of 5" });
    click(chip);
    expect(panel()).toBeInTheDocument();
    expect(marked()).toBe(members()[3]);
    await frame();
    expect(document.activeElement).toBe(members()[3].querySelector(".stack-member-open"));
    // The same chip closes it; Esc with the focus in the panel does too.
    click(chip);
    expect(panel()).toBeNull();
    click(chip);
    // One panel at the right at a time: the Ask panel closes the stack's, and the stack's the Ask panel.
    click(screen.getByRole("button", { name: "Ask · PR · A" }));
    expect(panel()).toBeNull();
    expect(screen.getByRole("complementary", { name: "Ask about this PR" })).toBeInTheDocument();
    click(chip);
    expect(panel()).toBeInTheDocument();
    expect(screen.queryByRole("complementary", { name: "Ask about this PR" })).toBeNull();
  });

  it("shows no Stack chip on a review outside any stack", async () => {
    renderWithFakeHost({ openOnReady: `/reviews/${NAME_RUN}` });
    await screen.findByRole("button", { name: "Back to the list" });
    await screen.findByText("example-org/widgets#133");
    expect(screen.queryByRole("button", { name: /^Stack · / })).toBeNull();
  });

  it("selects the whole stack in the list, going back to it from a review", async () => {
    renderWithFakeHost({ openOnReady: `/reviews/${RETRY_RUN}`, status: ownStack() });
    click(await screen.findByRole("button", { name: "Stack · 4 of 5" }));
    click(within(panel()!).getByRole("button", { name: "Select whole stack" }));
    const bar = await screen.findByRole("region", { name: "Selected reviews" });
    expect(bar).toHaveTextContent("5 selected in 3 sections");
    expect(panel()).toBeInTheDocument();
  });

  it("reruns each review of the stack Rerun fits, saying at once what it does and then what it did", async () => {
    const host = await openList();
    click(header("look"));
    click(within(panel()!).getByRole("button", { name: "Rerun stack" }));
    // At once, before the call returns.
    expect(within(panel()!).getByRole("status")).toHaveTextContent("Starting 4 reruns…");
    expect(members()[0].querySelector(".stack-member-meta")).toHaveTextContent("starting rerun…");
    await said("Queued 4 reruns; they start as slots free. Left “feat(api): page the orders list” alone: still running.");
    expect(host.calls("retry")).toEqual([
      ["--item", "20310727T010246Z-101", "--item", "20310727T011502Z-107", "--item", RETRY_RUN, "--item", NAME_RUN],
    ]);
  });
});
