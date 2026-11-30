import { fireEvent as dom, screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ListStack, StatusItem, StatusReview, WhooperStatus } from "./protocol";
import { renderWithFakeHost } from "./test/connect";

// The Reviews and Past reviews lists show the reviews of one stack of pull requests as one block, in
// the section of its most urgent review, on invented reviews dated in the machine's own zone.

const click = (element: Element, init: object = {}) => (dom.click(element, init), flush());
const press = (key: string, init: object = {}) => (dom.keyDown(document.activeElement ?? document.body, { key, ...init }), flush());

/** Noon here on Jul 27, 2031: the page's today. */
const NOW = new Date(2031, 6, 27, 12, 0, 0);
const REPO = "example-org/widgets";

/** PR pr's place in the stack 11 <- 12 <- 13 <- 14, onto main. */
function inStack(pr: number, size = 4): ListStack {
  const position = pr - 10;
  return {
    id: `${REPO}#11`,
    position,
    size,
    parent: position === 1 ? null : `${REPO}#${pr - 1}`,
    children: position === size ? [] : [`${REPO}#${pr + 1}`],
    bottom_base_ref: "main",
  };
}

type Kind = "ready" | "look" | "failed" | "reviewing";
const ITEMS: Record<Kind, Partial<StatusItem>> = {
  ready: { group: "ready", dot: "success" },
  look: { group: "look", dot: "attention" },
  failed: { group: "failed", dot: "error" },
  reviewing: { group: "reviewing", dot: "running", actions: ["skip"] },
};

/** A review of PR pr in group kind that started `minute` minutes past 8 this morning, so a later
 * one is newer, with its status format 2 item; fields change it. */
function review(pr: number, kind: Kind, minute: number, fields: Partial<StatusReview> = {}): [StatusReview, StatusItem | null] {
  const when = new Date(2031, 6, 27, 8, minute);
  const runId = `${when.toISOString().replace(/[-:]/g, "").slice(0, 15)}Z-${pr}`;
  const title = `Change number ${pr}`;
  const r: StatusReview = {
    run_id: runId, repo: REPO, pr, title, author: "alex", url: `https://github.com/${REPO}/pull/${pr}`,
    started_at: when.toISOString(), ended_at: kind === "reviewing" ? null : when.toISOString(),
    outcome: kind === "reviewing" ? "running" : kind === "failed" ? "failed" : "reviewed", verdict: null, skipped: false, findings: 1,
    safe_to_approve: kind === "ready", submitted: null, needs_you: kind !== "reviewing", cause: null, head_sha: "1111111", pr_head_sha: "1111111",
    skipped_by_user: false, removed_by_user: false, stack: null, ...fields,
  };
  if (r.removed_by_user) return [r, null];
  return [r, { id: runId, title, detail: `widgets#${pr} · @alex`, project: null, updated_at: when.toISOString(), route: `/reviews/${runId}`,
    actions: ["retry", "skip", "remove"], dot: "idle", group: "look", ...ITEMS[kind] }];
}

function statusOf(...pairs: [StatusReview, StatusItem | null][]): Partial<WhooperStatus> {
  const sorted = [...pairs].sort((a, b) => Date.parse(b[0].started_at) - Date.parse(a[0].started_at));
  return { blocked: null, blockers: [], agent: { words: "Running", dot: "idle" }, reviews: sorted.map(([r]) => r), items: sorted.flatMap(([, item]) => (item ? [item] : [])) };
}

/** The stack of four, bottom up: failed, needs a look, ready (the newest), and reviewing; beside it
 * 20 needs a look and 21 is ready, older than 13. */
const STACK = () =>
  statusOf(
    review(11, "failed", 1, { stack: inStack(11) }),
    review(12, "look", 2, { stack: inStack(12), additions: 78, deletions: 1, changed_files: 2 }),
    review(13, "ready", 30, { stack: inStack(13) }),
    review(14, "reviewing", 4, { stack: inStack(14) }),
    review(20, "look", 10),
    review(21, "ready", 20),
  );

const headings = () => [...document.querySelectorAll(".w-section-title")].map((heading) => heading.textContent);
const section = (id: string) => document.querySelector<HTMLElement>(`[data-section="${id}"]`)!;
const block = () => document.querySelector<HTMLElement>(`[data-stack="${REPO}#11"]`)!;
const fold = () => block().querySelector<HTMLElement>(".w-stack-fold")!;
/** What a section shows, in order: each row's title, and a stack's header as "stack". */
const shownIn = (id: string) =>
  [...section(id).querySelectorAll<HTMLElement>(":scope > .w-rows > li")].map((li) => (li.dataset.stack ? "stack" : li.querySelector(".w-row-title")!.textContent));
const details = () => [...block().querySelectorAll(".w-row-detail")].map((detail) => detail.textContent);
const bar = () => screen.queryByRole("region", { name: "Selected reviews" });
const said = (text: string | RegExp) => waitFor(() => expect(screen.getByRole("status")).toHaveTextContent(text));

describe("stacks in the lists", () => {
  beforeEach(() => vi.useFakeTimers({ toFake: ["Date"], now: NOW }));
  afterEach(() => vi.useRealTimers());

  it("shows a stack as one block, bottom first, in its most urgent review's section, and counts each review in its own section", async () => {
    renderWithFakeHost({ openOnReady: "/", status: STACK() });
    await screen.findByRole("list", { name: "Ready to approve" });
    // Each section counts its own status's reviews, those in the stack under Ready to approve too.
    expect(headings()).toEqual(["Ready to approve · 2", "Needs a look · 2", "Review failed · 1", "Reviewing · 1"]);
    // The block takes the place of 13, the newest of Ready to approve.
    expect(shownIn("ready")).toEqual(["stack", "Change number 21"]);
    expect(fold()).toHaveTextContent(/^Stack · 4 PRs · main$/);
    expect(fold()).toHaveAttribute("aria-expanded", "true");
    expect([...block().querySelectorAll(".w-row-title")].map((t) => t.textContent)).toEqual(["Change number 11", "Change number 12", "Change number 13", "Change number 14"]);
    // Each row says its place and its own status, and keeps its PR's size.
    expect(details()).toEqual([
      "1 of 4 · Review failed · widgets#11 · @alex",
      "2 of 4 · Needs a look · widgets#12 · @alex · +78 −1 · 2 files",
      "3 of 4 · Ready to approve · widgets#13 · @alex",
      "4 of 4 · Reviewing · widgets#14 · @alex",
    ]);
    // No review shows twice: the other sections say which of theirs show in the stack.
    expect(shownIn("look")).toEqual(["Change number 20"]);
    expect(section("look").querySelector(".w-elsewhere")).toHaveTextContent("1 shows in a stack under Ready to approve");
    expect(shownIn("failed")).toEqual([]);
    expect(section("failed").querySelector(".w-elsewhere")).toHaveTextContent("1 shows in a stack under Ready to approve");
    expect(section("reviewing").querySelector(".w-elsewhere")).toHaveTextContent("1 shows in a stack under Ready to approve");
    expect(section("ready").querySelector(".w-elsewhere")).toBeNull();
    expect(document.querySelectorAll("[data-row]")).toHaveLength(6);
  });

  it("places the stack by its most urgent review: in Needs a look once none is ready", async () => {
    renderWithFakeHost({
      openOnReady: "/",
      status: statusOf(review(11, "failed", 1, { stack: inStack(11, 3) }), review(12, "look", 2, { stack: inStack(12, 3) }), review(13, "reviewing", 3, { stack: inStack(13, 3) })),
    });
    await screen.findByRole("list", { name: "Needs a look" });
    expect(headings()).toEqual(["Needs a look · 1", "Review failed · 1", "Reviewing · 1"]);
    expect(shownIn("look")).toEqual(["stack"]);
    expect(fold()).toHaveTextContent("Stack · 3 PRs · main");
  });

  it("folds a stack to its header, which then counts its reviews by status", async () => {
    renderWithFakeHost({ openOnReady: "/", status: STACK() });
    await screen.findByRole("list", { name: "Ready to approve" });
    click(fold());
    expect(fold()).toHaveAttribute("aria-expanded", "false");
    expect(block().querySelectorAll("[data-row]")).toHaveLength(0);
    expect(fold()).toHaveTextContent(/^Stack · 4 PRs · main· 1 ready to approve, 1 needs a look, 1 review failed, 1 reviewing$/);
    click(fold());
    expect(block().querySelectorAll("[data-row]")).toHaveLength(4);
    expect(block().querySelector(".w-stack-counts")).toBeNull();
  });

  it("selects the whole stack from its checkbox, and runs its ⋯ menu's actions on the reviews they fit", async () => {
    const host = renderWithFakeHost({ openOnReady: "/", status: STACK() });
    await screen.findByRole("list", { name: "Ready to approve" });
    const box = screen.getByRole("checkbox", { name: "Select the stack of 4" });
    click(box);
    expect(bar()).toHaveTextContent("4 selected in 4 sections");
    expect((box as HTMLInputElement).checked).toBe(true);
    click(screen.getByRole("checkbox", { name: "Select Change number 12" }));
    expect((box as HTMLInputElement).indeterminate).toBe(true);
    click(box);
    expect(bar()).toHaveTextContent("4 selected in 4 sections");
    click(box);
    expect(bar()).toBeNull();

    click(screen.getByRole("button", { name: "Actions for the stack of 4" }));
    const items = await screen.findAllByRole("menuitem");
    expect(items.map((item) => item.textContent)).toEqual(["Skip all 4", "Remove 3 of 4 from the list", "Rerun 3 of 4"]);
    const rerun = items[2];
    await waitFor(() => expect(rerun).not.toHaveAttribute("data-disabled"));
    click(rerun);
    await said("Queued 3 reruns for the next round. Left “Change number 14” alone: still running.");
    expect(host.calls("retry")).toEqual([
      ["--item", expect.stringMatching(/Z-11$/), "--item", expect.stringMatching(/Z-12$/), "--item", expect.stringMatching(/Z-13$/)],
    ]);
  });

  it("walks j and k into a stack: its header, then each review bottom first, past its reviews while it is folded; x on the header selects it", async () => {
    renderWithFakeHost({ openOnReady: "/", status: STACK() });
    await screen.findByRole("list", { name: "Ready to approve" });
    const selected = () => {
      const at = document.querySelector<HTMLElement>("[data-selected]")!;
      return at.classList.contains("w-stack-head") ? "stack" : at.querySelector(".w-row-title")!.textContent;
    };
    const walk = (count: number) => Array.from({ length: count }, () => (press("j"), selected()));
    expect(walk(7)).toEqual(["stack", "Change number 11", "Change number 12", "Change number 13", "Change number 14", "Change number 21", "Change number 20"]);
    expect(document.activeElement).toHaveTextContent("Change number 20");
    // Around to the first stop, the stack's header, which has the focus.
    press("j");
    expect(selected()).toBe("stack");
    expect(document.activeElement).toBe(fold());
    press("x");
    expect(bar()).toHaveTextContent("4 selected in 4 sections");
    press("Escape");
    // Folded, the stack is one stop.
    click(fold());
    expect(walk(2)).toEqual(["Change number 21", "Change number 20"]);
    press("k");
    press("k");
    expect(selected()).toBe("stack");
    // Enter on the body opens the folded stack again.
    (document.activeElement as HTMLElement).blur();
    press("Enter");
    expect(fold()).toHaveAttribute("aria-expanded", "true");
  });

  it("shows a review as a plain row once the search leaves out the rest of its stack", async () => {
    renderWithFakeHost({ openOnReady: "/", status: STACK() });
    await screen.findByRole("list", { name: "Ready to approve" });
    dom.input(screen.getByRole("searchbox", { name: "Search reviews" }), { target: { value: "#12" } });
    flush();
    await waitFor(() => expect(headings()).toEqual(["Needs a look · 1"]));
    expect(block()).toBeNull();
    expect(shownIn("look")).toEqual(["Change number 12"]);
    expect(section("look").querySelector(".w-row-detail")).toHaveTextContent(/^widgets#12 · @alex · \+78 −1 · 2 files$/);
  });

  it("groups a stack among the removed reviews in Past reviews", async () => {
    renderWithFakeHost({
      openOnReady: "/past",
      status: statusOf(
        review(11, "look", 1, { removed_by_user: true, stack: inStack(11, 2) }),
        review(12, "look", 2, { removed_by_user: true, stack: inStack(12, 2) }),
        review(30, "look", 3, { removed_by_user: true }),
      ),
    });
    await screen.findByRole("list", { name: "Removed" });
    expect(headings()).toEqual(["Removed · 3"]);
    expect(shownIn("removed")).toEqual(["Change number 30", "stack"]);
    expect(fold()).toHaveTextContent("Stack · 2 PRs · main");
    expect(details().map((d) => d.split(" · ").slice(0, 2).join(" · "))).toEqual(["1 of 2 · Removed", "2 of 2 · Removed"]);
    click(screen.getByRole("button", { name: "Actions for the stack of 2" }));
    expect((await screen.findAllByRole("menuitem")).map((item) => item.textContent)).toEqual(["Restore all 2 to the list"]);
  });
});
