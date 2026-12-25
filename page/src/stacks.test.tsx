import { fireEvent as dom, screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { GithubReview, ListStack, StatusItem, StatusReview, StatusWithReviews } from "./protocol";
import { githubWords } from "./stacks";
import * as fixtures from "./fixtures";
import { renderWithFakeHost } from "./test/connect";
import { getStatus } from "./test/status";

// The Reviews and Past reviews lists show the reviews of one stack of pull requests as one group in
// each section that holds some of them, on invented reviews dated in the machine's own zone.

const click = (element: Element, init: object = {}) => (dom.click(element, init), flush());
const press = (key: string, init: object = {}) => (dom.keyDown(document.activeElement ?? document.body, { key, ...init }), flush());

/** Noon here on Jul 27, 2031: the page's today. */
const NOW = new Date(2031, 6, 27, 12, 0, 0);
const REPO = "example-org/widgets";

/** PR pr's place in the stack 11 <- 12 <- ... of size PRs, onto main. */
function inStack(pr: number, size = 5): ListStack {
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
  reviewing: { group: "reviewing", dot: "running", actions: ["park"] },
};

/** A review of PR pr in group kind that started `minute` minutes past 8 this morning, so a later
 * one is newer, with its status format 2 item; fields change it. */
function review(pr: number, kind: Kind, minute: number, fields: Partial<StatusReview> = {}): [StatusReview, StatusItem | null] {
  const when = new Date(2031, 6, 27, 8, minute);
  const runId = `${when.toISOString().replace(/[-:]/g, "").slice(0, 15)}Z-${pr}`;
  const title = `Change number ${pr}`;
  const r: StatusReview = {
    ...fixtures.PLAIN_REVIEW,
    run_id: runId, repo: REPO, pr, title, author: "alex", url: `https://github.com/${REPO}/pull/${pr}`,
    started_at: when.toISOString(), ended_at: kind === "reviewing" ? null : when.toISOString(),
    outcome: kind === "reviewing" ? "running" : kind === "failed" ? "failed" : "reviewed", verdict: null, skipped: false, findings: 1,
    safe_to_approve: kind === "ready", submitted: null, needs_you: kind !== "reviewing", cause: null, head_sha: "1111111", pr_head_sha: "1111111",
    hold: null, removed_by_user: false, stack: null, ...fields,
  };
  if (r.removed_by_user) return [r, null];
  return [r, { id: runId, title, detail: `widgets#${pr} · @alex`, project: null, updated_at: when.toISOString(), route: `/reviews/${runId}`,
    actions: ["rerun", "park", "remove"], dot: "idle", group: "look", ...ITEMS[kind] }];
}

function statusOf(...pairs: [StatusReview, StatusItem | null][]): Partial<StatusWithReviews> {
  const sorted = [...pairs].sort((a, b) => Date.parse(b[0].started_at) - Date.parse(a[0].started_at));
  return { blocked: null, blockers: [], agent: { words: "Running", dot: "idle" }, reviews: sorted.map(([r]) => r), items: sorted.flatMap(([, item]) => (item ? [item] : [])) };
}

/** The stack of five, bottom up: 11 ready, 12 and 14 need a look, 13 (the newest) and 15 under
 * review; beside it 20 needs a look and 21 is ready, both newer than all of it but 13. */
const STACK = () =>
  statusOf(
    review(11, "ready", 1, { stack: inStack(11) }),
    review(12, "look", 2, { stack: inStack(12), additions: 78, deletions: 1, changed_files: 2 }),
    review(13, "reviewing", 30, { stack: inStack(13) }),
    review(14, "look", 4, { stack: inStack(14) }),
    review(15, "reviewing", 5, { stack: inStack(15) }),
    review(20, "look", 10),
    review(21, "ready", 20),
  );

const headings = () => [...document.querySelectorAll(".w-section-title")].map((heading) => heading.textContent);
const section = (id: string) => document.querySelector<HTMLElement>(`[data-section="${id}"]`)!;
/** The stack's group in section id. */
const group = (id: string) => section(id).querySelector<HTMLElement>(`[data-stack="${REPO}#11"]`)!;
/** The chevron that folds the stack's group in section id, and the header's words, which open the stack's panel. */
const fold = (id: string) => group(id).querySelector<HTMLElement>(".w-stack-fold")!;
const title = (id: string) => group(id).querySelector<HTMLElement>(".w-stack-open")!;
const elsewhere = (id: string) => group(id).querySelector<HTMLElement>(".w-stack-elsewhere")!;
/** What a section shows, in order: each row's title, and a stack's group as "stack". */
const shownIn = (id: string) =>
  [...section(id).querySelectorAll<HTMLElement>(":scope > .w-rows > li")].map((li) => (li.dataset.stack ? "stack" : li.querySelector(".w-row-title")!.textContent));
const details = (id: string) => [...group(id).querySelectorAll(".w-row-detail")].map((detail) => detail.textContent);
const bar = () => screen.queryByRole("region", { name: "Selected reviews" });
const said = (text: string | RegExp) => waitFor(() => expect(getStatus()).toHaveTextContent(text));
const opened = () => screen.findByRole("list", { name: "Ready to approve" });

describe("stacks in the lists", () => {
  beforeEach(() => vi.useFakeTimers({ toFake: ["Date"], now: NOW }));
  afterEach(() => vi.useRealTimers());

  it("shows, in each section, the stack's reviews of its status as one group, each with its place in the stack", async () => {
    renderWithFakeHost({ openOnReady: "/", status: STACK() });
    await opened();
    // Each section counts what it shows: its own status's reviews, those in the stack's group among them.
    expect(headings()).toEqual(["Ready to approve · 2", "Needs a look · 3", "Reviewing · 2"]);
    // Each group takes the place of the section's newest review of the stack.
    expect(shownIn("ready")).toEqual(["Change number 21", "stack"]);
    expect(shownIn("look")).toEqual(["Change number 20", "stack"]);
    expect(shownIn("reviewing")).toEqual(["stack"]);
    // A group of one still shows as the stack's, with the review's place in it.
    expect(title("ready")).toHaveTextContent(/^Stack · 1 of 5 PRs · main$/);
    expect(details("ready")).toEqual(["1 of 5 · widgets#11 · @alex"]);
    // A group of two or more by one author names the author once, in its header, not in each row.
    expect(title("look")).toHaveTextContent(/^Stack · 2 of 5 PRs · main · by @alex$/);
    expect(details("look")).toEqual(["2 of 5 · widgets#12 · +78 −1 · 2 files", "4 of 5 · widgets#14"]);
    expect(title("reviewing")).toHaveTextContent(/^Stack · 2 of 5 PRs · main · by @alex$/);
    expect(details("reviewing").map((d) => d.split(" · ")[0])).toEqual(["3 of 5", "5 of 5"]);
    // Each group says where the stack's other reviews are, in the sections' order.
    expect(elsewhere("ready")).toHaveTextContent(/^2 more in Needs a look, 2 in Reviewing$/);
    expect(elsewhere("look")).toHaveTextContent(/^1 more in Ready to approve, 2 in Reviewing$/);
    expect(elsewhere("reviewing")).toHaveTextContent(/^1 more in Ready to approve, 2 in Needs a look$/);
    // No review shows twice, and no section points to its reviews in another section's stack.
    expect(document.querySelectorAll("[data-row]")).toHaveLength(7);
    expect(screen.queryByText(/show in stacks?|shows in a stack/)).toBeNull();
  });

  it("jumps from a group's words to the stack's group in another section, unfolding what hides it", async () => {
    renderWithFakeHost({ openOnReady: "/", status: STACK() });
    await opened();
    click(within(elsewhere("ready")).getByRole("button", { name: "2 more in Needs a look" }));
    expect(document.activeElement).toBe(title("look"));
    expect(group("look").querySelector(".w-stack-head")).toHaveAttribute("data-selected");
    // A folded group in a folded section opens on the way.
    click(fold("reviewing"));
    expect(fold("reviewing")).toHaveAttribute("aria-expanded", "false");
    click(screen.getByRole("button", { name: "Reviewing · 2" }));
    expect(section("reviewing").querySelector(".w-rows")).toBeNull();
    click(within(elsewhere("look")).getByRole("button", { name: "2 in Reviewing" }));
    expect(document.activeElement).toBe(title("reviewing"));
    expect(fold("reviewing")).toHaveAttribute("aria-expanded", "true");
    expect(details("reviewing")).toHaveLength(2);
  });

  it("jumps to a group past the rows a section shows at first", async () => {
    const newer = Array.from({ length: 12 }, (_, i) => review(40 + i, "look", 40 + i));
    renderWithFakeHost({
      openOnReady: "/",
      status: statusOf(review(11, "ready", 1, { stack: inStack(11, 2) }), review(12, "look", 2, { stack: inStack(12, 2) }), ...newer),
    });
    await opened();
    expect(group("look")).toBeNull();
    click(within(elsewhere("ready")).getByRole("button", { name: "1 more in Needs a look" }));
    expect(document.activeElement).toBe(title("look"));
    expect(shownIn("look")).toHaveLength(13);
  });

  it("says how many of the stack's PRs the list leaves out", async () => {
    renderWithFakeHost({
      openOnReady: "/",
      status: statusOf(review(11, "look", 1, { stack: inStack(11, 3) }), review(12, "reviewing", 2, { stack: inStack(12, 3) })),
    });
    await screen.findByRole("list", { name: "Needs a look" });
    expect(title("look")).toHaveTextContent(/^Stack · 1 of 3 PRs · main$/);
    expect(elsewhere("look")).toHaveTextContent(/^1 more in Reviewing, 1 not shown$/);
    expect(within(elsewhere("look")).getAllByRole("button").map((b) => b.textContent)).toEqual(["1 more in Reviewing"]);
  });

  it("folds a group to its header, which still says where the others are", async () => {
    renderWithFakeHost({ openOnReady: "/", status: STACK() });
    await opened();
    click(fold("look"));
    expect(fold("look")).toHaveAttribute("aria-expanded", "false");
    expect(group("look").querySelectorAll("[data-row]")).toHaveLength(0);
    expect(title("look")).toHaveTextContent(/^Stack · 2 of 5 PRs · main · by @alex$/);
    expect(elsewhere("look")).toHaveTextContent("1 more in Ready to approve, 2 in Reviewing");
    // The other sections' groups stay open.
    expect(group("reviewing").querySelectorAll("[data-row]")).toHaveLength(2);
    click(fold("look"));
    expect(group("look").querySelectorAll("[data-row]")).toHaveLength(2);
  });

  it("selects a group's reviews from its checkbox, and the whole stack from its ⋯ menu", async () => {
    renderWithFakeHost({ openOnReady: "/", status: STACK() });
    await opened();
    const box = screen.getByRole("checkbox", { name: `Select the 2 PRs of stack ${REPO}#11 in Needs a look` });
    click(box);
    expect(bar()).toHaveTextContent("2 selected in Needs a look");
    expect((box as HTMLInputElement).checked).toBe(true);
    // The section's own checkbox, which also takes 20, is not checked.
    expect((screen.getByRole("checkbox", { name: "Select all 3 in Needs a look" }) as HTMLInputElement).indeterminate).toBe(true);
    click(screen.getByRole("checkbox", { name: "Select Change number 14" }));
    expect((box as HTMLInputElement).indeterminate).toBe(true);
    click(box);
    expect(bar()).toHaveTextContent("2 selected in Needs a look");
    click(box);
    expect(bar()).toBeNull();
    click(screen.getByRole("checkbox", { name: `Select the PR of stack ${REPO}#11 in Ready to approve` }));
    expect(bar()).toHaveTextContent("1 selected in Ready to approve");
    press("Escape");

    click(screen.getByRole("button", { name: `Actions for the 2 PRs of stack ${REPO}#11 in Reviewing` }));
    const items = await screen.findAllByRole("menuitem");
    expect(items.map((item) => item.textContent)).toEqual(["Park all 2", "Select whole stack"]);
    click(items[1]);
    await waitFor(() => expect(bar()).toHaveTextContent("5 selected in 3 sections"));
    expect(screen.getByRole("checkbox", { name: "Select Change number 20" })).not.toBeChecked();
  });

  it("runs a group's ⋯ menu's actions on the group's reviews alone", async () => {
    const host = renderWithFakeHost({ openOnReady: "/", status: STACK() });
    await opened();
    click(screen.getByRole("button", { name: `Actions for the 2 PRs of stack ${REPO}#11 in Needs a look` }));
    const items = await screen.findAllByRole("menuitem");
    expect(items.map((item) => item.textContent)).toEqual(["Park all 2", "Rerun all 2", "Remove all 2", "Select whole stack"]);
    const rerun = items[1];
    await waitFor(() => expect(rerun).not.toHaveAttribute("data-disabled"));
    click(rerun);
    await said("Queued 2 reruns; they start as slots free.");
    expect(host.calls("rerun")).toEqual([["--item", expect.stringMatching(/Z-12$/), "--item", expect.stringMatching(/Z-14$/)]]);
  });

  it("walks the sections in order with j and k, each group's header before its rows, and x selects the group", async () => {
    renderWithFakeHost({ openOnReady: "/", status: STACK() });
    await opened();
    const selected = () => {
      const at = document.querySelector<HTMLElement>("[data-selected]")!;
      return at.classList.contains("w-stack-head") ? `stack in ${at.closest<HTMLElement>("[data-section]")!.dataset.section}` : at.querySelector(".w-row-title")!.textContent;
    };
    const walk = (count: number) => Array.from({ length: count }, () => (press("j"), selected()));
    expect(walk(9)).toEqual([
      "Change number 21",
      "stack in ready",
      "Change number 11",
      "Change number 20",
      "stack in look",
      "Change number 12",
      "Change number 14",
      "stack in reviewing",
      "Change number 13",
    ]);
    expect(document.activeElement).toHaveTextContent("Change number 13");
    for (let i = 0; i < 4; i++) press("k");
    expect(selected()).toBe("stack in look");
    expect(document.activeElement).toBe(title("look"));
    press("x");
    expect(bar()).toHaveTextContent("2 selected in Needs a look");
    press("Escape");
    // Folded, the group is one stop.
    click(fold("look"));
    expect(walk(2)).toEqual(["stack in reviewing", "Change number 13"]);
    press("k");
    press("k");
    expect(selected()).toBe("stack in look");
    // Enter on the body opens the stack's panel.
    (document.activeElement as HTMLElement).blur();
    press("Enter");
    expect(screen.getByRole("complementary", { name: "Stack · 5 PRs · main" })).toBeInTheDocument();
    expect(title("look")).toHaveAttribute("aria-expanded", "true");
  });

  it("shows a review as a plain row once the search leaves out the rest of its stack", async () => {
    renderWithFakeHost({ openOnReady: "/", status: STACK() });
    await opened();
    dom.input(screen.getByRole("searchbox", { name: "Search reviews" }), { target: { value: "#12" } });
    flush();
    await waitFor(() => expect(headings()).toEqual(["Needs a look · 1"]));
    expect(group("look")).toBeNull();
    expect(shownIn("look")).toEqual(["Change number 12"]);
    expect(section("look").querySelector(".w-row-detail")).toHaveTextContent(/^widgets#12 · @alex · \+78 −1 · 2 files$/);
  });

  it("keeps each row's author in a group whose PRs more than one author wrote", async () => {
    const [r12, i12] = review(12, "look", 2, { stack: inStack(12), author: "sam" });
    renderWithFakeHost({
      openOnReady: "/",
      status: statusOf(review(11, "look", 1, { stack: inStack(11) }), [r12, { ...i12!, detail: "widgets#12 · @sam · follow-up · 3 of 7 open" }]),
    });
    await screen.findByRole("list", { name: "Needs a look" });
    expect(title("look")).toHaveTextContent(/^Stack · 2 of 5 PRs · main$/);
    expect(details("look")).toEqual(["1 of 5 · widgets#11 · @alex", "2 of 5 · widgets#12 · @sam · follow-up · 3 of 7 open"]);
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
    expect(title("removed")).toHaveTextContent(/^Stack · 2 PRs · main · by @alex$/);
    expect(elsewhere("removed")).toBeEmptyDOMElement();
    expect(details("removed").map((d) => d.split(" · ").slice(0, 2).join(" · "))).toEqual(["1 of 2 · widgets#11", "2 of 2 · widgets#12"]);
    click(screen.getByRole("button", { name: `Actions for the 2 PRs of stack ${REPO}#11 in Removed` }));
    expect((await screen.findAllByRole("menuitem")).map((item) => item.textContent)).toEqual(["Restore all 2 to the list", "Rerun all 2"]);
  });
});

describe("stacks Wooper saved whole", () => {
  beforeEach(() => vi.useFakeTimers({ toFake: ["Date"], now: NOW }));
  afterEach(() => vi.useRealTimers());

  // The stack 11 <- 12 <- ... <- 19 as the reviews' stack.json files give it: 11 ready; 12, 16, and
  // 18 need a look; 13 removed to Past reviews; 14, 15, 17 (a draft), and 19 never reviewed.
  const prs = Array.from({ length: 9 }, (_, i) => ({ repo: REPO, pr: 11 + i, title: `Saved title ${11 + i}`, draft: i === 6, github: null }));
  const stacks = { reviews: { [`${REPO}#11`]: { prs, cut: false } }, past: { [`${REPO}#11`]: { prs, cut: false } } };
  const status = () =>
    statusOf(
      review(11, "ready", 1, { stack: inStack(11, 9) }),
      review(12, "look", 2, { stack: inStack(12, 9) }),
      review(13, "look", 3, { stack: inStack(13, 9), removed_by_user: true }),
      review(16, "look", 6, { stack: inStack(16, 9) }),
      review(18, "look", 8, { stack: inStack(18, 9) }),
    );
  const requested = (pr: number) => ({
    ...fixtures.requestStack()[1],
    pr,
    url: `https://github.com/${REPO}/pull/${pr}`,
    title: `Saved title ${pr}`,
    stack: { id: 1, position: 1, size: 1, parent: null, children: [], base_sha: null },
  });
  const panel = () => screen.queryByRole("complementary", { name: "Stack · 9 PRs · main" });
  const members = () => [...panel()!.querySelectorAll<HTMLElement>(".stack-member")];
  const gaps = (id: string) => [...group(id).querySelectorAll(".w-stack-gap")].map((gap) => gap.textContent);

  it("places each row in the whole stack, says where its other PRs are, and marks the PRs never reviewed between rows", async () => {
    const host = renderWithFakeHost({ openOnReady: "/", status: status(), stacks });
    await opened();
    expect(title("ready")).toHaveTextContent(/^Stack · 1 of 9 PRs · main$/);
    expect(elsewhere("ready")).toHaveTextContent(/^3 more in Needs a look, 1 in Past reviews, 4 not reviewed$/);
    expect(title("look")).toHaveTextContent(/^Stack · 3 of 9 PRs · main · by @alex$/);
    expect(elsewhere("look")).toHaveTextContent(/^1 more in Ready to approve, 1 in Past reviews, 4 not reviewed$/);
    expect(details("look").map((d) => d.split(" · ")[0])).toEqual(["2 of 9", "6 of 9", "8 of 9"]);
    // 13, in Past reviews, makes no gap; 14 and 15 do, before 16, and 17 before 18, which links to GitHub.
    expect(gaps("look")).toEqual(["2 not reviewed · 4–5 of 9", "1 not reviewed · 7 of 9 · #17"]);
    expect(gaps("ready")).toEqual([]);
    click(within(group("look")).getByRole("link", { name: "#17" }));
    await waitFor(() => expect(host.opened).toEqual([`https://github.com/${REPO}/pull/17`]));
    // A gap opens the stack's panel, as the header's "4 not reviewed" does.
    click(within(group("look")).getByRole("button", { name: "2 not reviewed" }));
    expect(panel()).toBeInTheDocument();
  });

  it("groups a review alone in its list with the stack's PRs in the other list", async () => {
    renderWithFakeHost({ openOnReady: "/past", status: status(), stacks });
    await screen.findByRole("list", { name: "Removed" });
    expect(title("removed")).toHaveTextContent(/^Stack · 1 of 9 PRs · main$/);
    expect(elsewhere("removed")).toHaveTextContent(/^4 in Reviews, 4 not reviewed$/);
    expect(details("removed")[0].split(" · ")[0]).toBe("3 of 9");
  });

  it("lists every PR of the whole stack in its panel, in order, and requests a review of one never reviewed", async () => {
    renderWithFakeHost({ openOnReady: "/", status: status(), stacks, request: (text) => [requested(Number(text.split("#")[1]))], userStart: { start: "started" } });
    await opened();
    click(within(elsewhere("look")).getByRole("button", { name: "4 not reviewed" }));
    expect(panel()).toBeInTheDocument();
    expect(panel()!.querySelector(".stack-panel-count")).toHaveTextContent(/^5 reviewed · 4 not reviewed$/);
    expect(members().map((m) => m.querySelector(".stack-member-place")!.textContent)).toEqual(Array.from({ length: 9 }, (_, i) => `${i + 1} of 9`));
    expect(members().map((m) => m.querySelector(".stack-member-open")!.textContent)).toEqual([
      "Change number 11",
      "Change number 12",
      "Change number 13",
      "Saved title 14",
      "Saved title 15",
      "Change number 16",
      "Saved title 17",
      "Change number 18",
      "Saved title 19",
    ]);
    expect(members()[2].querySelector(".stack-member-meta")).toHaveTextContent(/^Removed · @alex/);
    expect(members()[6].querySelector(".stack-member-meta")).toHaveTextContent(/^Not reviewed · draft · widgets#17$/);
    const asks = () => members().filter((m) => within(m).queryByRole("button", { name: "Request review" }));
    expect(asks().map((m) => m.dataset.member)).toEqual([14, 15, 17, 19].map((pr) => `pr:${REPO}#${pr}`));
    click(within(members()[3]).getByRole("button", { name: "Request review" }));
    await waitFor(() => expect(getStatus(panel()!)).toHaveTextContent("Started a review of “Saved title 14”."));
    // Once queued, 14 shows as under review, and Request review leaves it.
    await waitFor(() => expect(members()[3].querySelector(".stack-member-meta")).toHaveTextContent(/^Reviewing/));
    expect(asks()).toHaveLength(3);
  });

  it("opens a PR's newest review before the span, and says the user's own review on GitHub, offering Request review only where nobody reviewed", async () => {
    // Yesterday Wooper reviewed 14, the user approved it, and removed the review, so today's span
    // leaves it out; 14's head moved by 2 commits since. The user approved 15 on GitHub without
    // Wooper, commented on 17, asked for changes on 12, which Wooper's review in the list still
    // shows as needing a look, and never reviewed 19.
    const yesterday = new Date(2031, 6, 26, 9, 0).toISOString();
    const reviewed: Record<number, GithubReview> = {
      12: { state: "changes_requested", commit: "1111111", head_moved: false, new_commits: null },
      14: { state: "approved", commit: "1111111", head_moved: true, new_commits: 2 },
      15: { state: "approved", commit: "2222222", head_moved: false, new_commits: null },
      17: { state: "commented", commit: null, head_moved: false, new_commits: null },
    };
    const known = prs.map((p) => ({ ...p, github: reviewed[p.pr] ?? null }));
    const saved = { reviews: { [`${REPO}#11`]: { prs: known, cut: false } }, past: { [`${REPO}#11`]: { prs: known, cut: false } } };
    const old = "20310726T160000Z-14";
    const host = renderWithFakeHost({
      openOnReady: "/",
      stacks: saved,
      status: statusOf(
        review(11, "ready", 1, { stack: inStack(11, 9) }),
        review(12, "look", 2, { stack: inStack(12, 9) }),
        review(13, "look", 3, { stack: inStack(13, 9), removed_by_user: true }),
        review(14, "ready", 0, { run_id: old, started_at: yesterday, ended_at: yesterday, removed_by_user: true, submitted: { event: "APPROVE", at: yesterday } }),
        review(16, "look", 6, { stack: inStack(16, 9) }),
        review(18, "look", 8, { stack: inStack(18, 9) }),
      ),
    });
    await opened();
    // Only 19 is not reviewed now: 14 has Wooper's review, 15 and 17 the user's.
    expect(elsewhere("look")).toHaveTextContent(/^1 more in Ready to approve, 1 in Past reviews, 1 not reviewed$/);
    expect(gaps("look")).toEqual([]);
    click(within(elsewhere("look")).getByRole("button", { name: "1 not reviewed" }));
    expect(panel()!.querySelector(".stack-panel-count")).toHaveTextContent(/^8 reviewed · 1 not reviewed$/);
    const meta = (i: number) => members()[i].querySelector(".stack-member-meta");
    expect(meta(1)).toHaveTextContent(/^Changes requested · @alex · 1 draft comment · widgets#12$/);
    expect(members()[3].dataset.member).toBe(old);
    expect(meta(3)).toHaveTextContent(/^Approved · 2 new commits since · @alex · 1 draft comment · widgets#14$/);
    expect(meta(4)).toHaveTextContent(/^Approved · widgets#15$/);
    expect(meta(6)).toHaveTextContent(/^Commented · draft · widgets#17$/);
    expect(meta(8)).toHaveTextContent(/^Not reviewed · widgets#19$/);
    const asks = () => members().filter((m) => within(m).queryByRole("button", { name: "Request review" }));
    expect(asks().map((m) => m.dataset.member)).toEqual([`pr:${REPO}#19`]);
    // 14's title opens its review, not the PR on GitHub as for a PR Wooper never reviewed.
    click(within(members()[3]).getByRole("button", { name: "Change number 14" }));
    await waitFor(() => expect(members()[3]).toHaveAttribute("aria-current", "true"));
    expect(host.opened).toEqual([]);
  });

  it("words the user's own review on GitHub", () => {
    const approved: GithubReview = { state: "approved", commit: "1111111", head_moved: false, new_commits: null };
    expect(githubWords(approved)).toBe("Approved");
    expect(githubWords({ ...approved, head_moved: true, new_commits: 1 })).toBe("Approved · 1 new commit since");
    expect(githubWords({ ...approved, head_moved: true })).toBe("Approved · new commits since");
    expect(githubWords({ ...approved, state: "commented" })).toBe("Commented");
    expect(githubWords({ ...approved, state: "changes_requested" })).toBe("Changes requested");
  });
});
