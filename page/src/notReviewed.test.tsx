import { fireEvent as dom, screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { notReviewed, status } from "./fixtures";
import type { StatusItem, StatusReview, WhooperStatus } from "./protocol";
import { renderWithFakeHost } from "./test/connect";

// The reviews the review agent declined, in Not reviewed: each row's one-line reason, Review anyway on
// a row, on the section, and on the opened review, which shows the reason, not a walkthrough.

const click = (element: Element) => (dom.click(element), flush());

/** Noon here on Jul 27, 2031: the page's today. */
const NOW = new Date(2031, 6, 27, 12, 0, 0);
const morning = (pr: number) => new Date(2031, 6, 27, 8, 0, pr);
const REASON = "This untagged team ask is not small or mechanical: it rewrites the exporter.";

/** Review pr from this morning, a higher PR newer, in Needs a look unless fields and item say otherwise. */
function review(pr: number, fields: Partial<StatusReview> = {}, item: Partial<StatusItem> = {}): [StatusReview, StatusItem] {
  const when = morning(pr);
  const runId = `${when.toISOString().replace(/[-:]/g, "").slice(0, 15)}Z-${pr}`;
  const ended = new Date(when.getTime() + 10 * 60_000).toISOString();
  const title = `Change number ${pr}`;
  return [
    { run_id: runId, repo: "example-org/widgets", pr, title, author: "alex", url: `https://github.com/example-org/widgets/pull/${pr}`,
      started_at: when.toISOString(), ended_at: ended, outcome: "reviewed", verdict: "look_first", skipped: false, findings: 1,
      safe_to_approve: false, submitted: null, needs_you: true, cause: null, head_sha: "1111111", pr_head_sha: "1111111",
      skipped_by_user: false, removed_by_user: false, ...fields },
    { id: runId, group: "look", title, detail: `widgets#${pr} · @alex · 1 finding`, dot: "attention", project: null, updated_at: ended,
      route: `/reviews/${runId}`, actions: ["retry", "skip", "remove"], ...item },
  ];
}
const look = (pr: number) => review(pr);
const failed = (pr: number) =>
  review(pr, { outcome: "failed", verdict: null }, { group: "failed", dot: "error", detail: `widgets#${pr} · @alex · The review ran past its time limit` });
const declined = (pr: number) =>
  review(pr, { skipped: true, findings: 0, needs_you: false, not_reviewed_reason: REASON },
    { group: "not-reviewed", dot: "idle", detail: `widgets#${pr} · @alex · ${REASON}`, actions: ["review-anyway", "skip", "remove"] });
const running = (pr: number) =>
  review(pr, { outcome: "running", ended_at: null, needs_you: false, verdict: null },
    { group: "reviewing", dot: "running", actions: ["skip"], detail: `widgets#${pr} · @alex · reviewing since 8:00 AM` });

function statusOf(...pairs: [StatusReview, StatusItem][]): Partial<WhooperStatus> {
  const sorted = [...pairs].sort((a, b) => Date.parse(b[0].started_at) - Date.parse(a[0].started_at));
  return { blocked: null, blockers: [], agent: { words: "Running", dot: "idle" }, reviews: sorted.map(([r]) => r), items: sorted.map(([, i]) => i) };
}

const headings = () => [...document.querySelectorAll(".w-section-title")].map((heading) => heading.textContent);
const section = (name: string) => document.querySelector<HTMLElement>(`[data-section="${name}"]`)!;
const link = (id: string) => section(id).querySelector<HTMLElement>(".w-section-head .w-link");
const said = (text: string | RegExp) => waitFor(() => expect(screen.getByRole("status")).toHaveTextContent(text));
const enabled = (find: () => HTMLElement) =>
  waitFor(
    () => {
      expect(find()).toBeEnabled();
      return find();
    },
    { timeout: 2_000 },
  );
async function choose(item: string) {
  const choice = await screen.findByRole("menuitem", { name: item });
  await waitFor(() => expect(choice).not.toHaveAttribute("data-disabled"), { timeout: 2_000 });
  click(choice);
}

describe("Not reviewed in the Reviews tab", () => {
  beforeEach(() => vi.useFakeTimers({ toFake: ["Date"], now: NOW }));
  afterEach(() => vi.useRealTimers());

  it("lists the reviews the agent declined after Review failed, each with its reason on one line, and counts none as waiting on you", async () => {
    renderWithFakeHost({ openOnReady: "/", status: statusOf(look(1), failed(2), declined(3), declined(4), running(5)) });
    await screen.findByRole("list", { name: "Not reviewed" });
    expect(headings()).toEqual(["Needs a look · 1", "Review failed · 1", "Not reviewed · 2", "Reviewing · 1"]);
    const row = section("not-reviewed").querySelector(".w-row")!;
    expect(row.querySelector(".w-row-title")).toHaveTextContent("Change number 4");
    expect(row.querySelector(".w-row-detail")).toHaveTextContent(`widgets#4 · @alex · ${REASON}`);
    // The row's detail stays one line, cut to fit.
    expect(getComputedStyle(row.querySelector(".w-row-detail")!).whiteSpace).not.toBe("pre-wrap");
    // Only Needs a look and Review failed wait on you.
    expect(screen.getByText("2 waiting on you")).toBeInTheDocument();
    expect(link("not-reviewed")).toHaveTextContent(/^Review anyway all 2$/);
  });

  it("reviews one anyway from its row at once, and says what it queued", async () => {
    const host = renderWithFakeHost({ openOnReady: "/", status: statusOf(look(1), declined(3), declined(4)) });
    await screen.findByRole("list", { name: "Not reviewed" });
    click(screen.getByRole("button", { name: "Actions for Change number 3" }));
    await choose("Review anyway");
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
    await said(/^Queued a full review of “Change number 3”\.$/);
    expect(host.calls("review-anyway")).toEqual([[expect.stringMatching(/Z-3$/)]]);
    // The full review waits for its round in Reviewing, and says so.
    await waitFor(() => expect(headings()).toEqual(["Needs a look · 1", "Not reviewed · 1", "Reviewing · 1"]));
    expect(section("reviewing").querySelector(".w-row-detail")).toHaveTextContent("widgets#3 · @alex · Full review queued · next round");
  });

  it("asks before Review anyway all, then queues each with one call and reports each one's result", async () => {
    const host = renderWithFakeHost({
      openOnReady: "/",
      status: statusOf(declined(3), declined(4), declined(5)),
      refuse: (action, args) => (action === "review-anyway" && args[0].endsWith("Z-4") ? "whooper-rerun: gh: could not read the PR's head" : null),
    });
    await screen.findByRole("list", { name: "Not reviewed" });
    click(await enabled(() => link("not-reviewed")!));
    const asked = await screen.findByRole("alertdialog", { name: "Review anyway 3 reviews?" });
    expect(asked).toHaveTextContent("The next round reviews each of their pull requests in full");
    click(within(asked).getByRole("button", { name: "Review anyway 3 reviews" }));
    // At once, the line says what runs, and each row says it is being queued.
    expect(screen.getByRole("status")).toHaveTextContent("Queuing 3 full reviews…");
    await said(/^Queued 2 full reviews for the next round\.$/);
    expect(screen.getByRole("alert")).toHaveTextContent("Failed: “Change number 4”: whooper-rerun: gh: could not read the PR's head");
    expect(host.calls("review-anyway")).toEqual([
      ["--item", expect.stringMatching(/Z-5$/), "--item", expect.stringMatching(/Z-4$/), "--item", expect.stringMatching(/Z-3$/)],
    ]);
    await waitFor(() => expect(headings()).toEqual(["Not reviewed · 1", "Reviewing · 2"]));
  });
});

describe("an opened review the agent declined", () => {
  const { records, reviews, items } = notReviewed();
  const run = records[0].run_id;
  const base = status();

  it("shows why it was skipped and Review anyway, not a walkthrough, and queues a full review", async () => {
    const host = renderWithFakeHost({
      openOnReady: `/reviews/${run}`,
      status: { reviews: [...reviews, ...base.reviews], items: [...items, ...base.items] },
    });
    expect(await screen.findByRole("heading", { name: "Not reviewed" })).toBeInTheDocument();
    expect(screen.getByText(records[0].findings!.skip_reason)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Walkthrough" })).not.toBeInTheDocument();
    expect(screen.queryByRole("region", { name: "Submit review" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Rerun review" })).not.toBeInTheDocument();
    click(await enabled(() => screen.getByRole("button", { name: "Review anyway" })));
    expect(screen.getByRole("status")).toHaveTextContent("Queuing a full review…");
    const queued = await waitFor(() => {
      const line = screen.getAllByRole("status").find((s) => /queued a full review of example-org\/billing#140/.test(s.textContent ?? ""));
      expect(line).toBeDefined();
      return line!;
    });
    expect(within(queued).getByRole("button", { name: "Poll now" })).toBeInTheDocument();
    expect(host.calls("review-anyway")).toEqual([[run]]);
    // The card says when the full review runs, and Review anyway waits for it.
    expect(await screen.findByText("Full review queued · next round")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Review anyway" })).toBeDisabled();
  });
});
