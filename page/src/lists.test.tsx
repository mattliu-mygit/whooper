import { fireEvent as dom, screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { StatusItem, StatusReview, WhooperStatus } from "./protocol";
import { renderWithFakeHost } from "./test/connect";

// The span of time the Reviews and Past reviews lists show, how they count and page their rows, and
// acting on many selected reviews at once, on invented reviews dated in the machine's own zone, so
// that "today" is the same day wherever the tests run.

const click = (element: Element, init: object = {}) => (dom.click(element, init), flush());
const press = (key: string, init: object = {}) => (dom.keyDown(document.activeElement ?? document.body, { key, ...init }), flush());

/** Noon here on Jul 27, 2031: the page's today. */
const NOW = new Date(2031, 6, 27, 12, 0, 0);
const at = (day: number, hour: number, minute = 0) => new Date(2031, 6, day, hour, minute);

/** A review of PR pr that started at `when` and waits on the user in Needs a look, with its status
 * format 2 item; fields and item change it. */
function review(pr: number, when: Date, fields: Partial<StatusReview> = {}, item: Partial<StatusItem> = {}): [StatusReview, StatusItem] {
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

/** The status the fake host starts from: these reviews, newest first, and no cause that stops them. */
function statusOf(...pairs: [StatusReview, StatusItem | null][]): Partial<WhooperStatus> {
  const sorted = [...pairs].sort((a, b) => Date.parse(b[0].started_at) - Date.parse(a[0].started_at));
  return {
    blocked: null,
    blockers: [],
    agent: { words: "Running", dot: "idle" },
    reviews: sorted.map(([r]) => r),
    items: sorted.flatMap(([, item]) => (item ? [item] : [])),
  };
}

/** count reviews from this morning, a minute apart, the newest first. */
const today = (count: number) => Array.from({ length: count }, (_, i) => review(i + 1, new Date(at(27, 11).getTime() - i * 60_000)));

const list = (name = "Reviews") => screen.findByRole("list", { name });
const rows = (element: HTMLElement) => within(element).queryAllByRole("listitem");
const line = () => document.querySelector(".w-list-line")!;
const bar = () => screen.queryByRole("region", { name: "Selected reviews" });
const tab = (name: string) => within(screen.getByRole("navigation", { name: "Whooper" })).getByRole("button", { name: new RegExp(`^${name}`) });
const enabled = (find: () => HTMLElement) =>
  waitFor(
    () => {
      expect(find()).toBeEnabled();
      return find();
    },
    { timeout: 2_000 },
  );
/** Picks a span from the menu the button that names the current one opens. */
async function pickSpan(current: string, next: string) {
  click(screen.getByRole("button", { name: current }));
  click(await screen.findByRole("menuitemradio", { name: next }));
}

describe("the span the lists show, and their counts and pages", () => {
  beforeEach(() => vi.useFakeTimers({ toFake: ["Date"], now: NOW }));
  afterEach(() => vi.useRealTimers());

  it("shows today's reviews first, counts the older ones that still wait on you, and widens to 7 days, 30 days, or all time", async () => {
    const waits = review(41, at(24, 10));
    const failed = review(42, at(20, 9), { outcome: "failed", verdict: null }, { group: "failed", dot: "error", detail: "widgets#42 · @alex · The review ran past its time limit" });
    const skipped = review(43, at(23, 10), { skipped_by_user: true, needs_you: false }, { group: "done", dot: "idle", actions: ["retry", "remove"] });
    const host = renderWithFakeHost({ openOnReady: "/", status: statusOf(...today(3), waits, failed, skipped) });
    const reviews = await list();
    expect(host.calls("reviews")).toEqual([["--since", new Date(2031, 6, 27).toISOString()]]);
    expect(rows(reviews)).toHaveLength(3);
    expect(line()).toHaveTextContent("3 reviews from today · 2 older ones still wait on you");
    // The tab counts every review that waits on you, however old.
    expect(tab("Reviews")).toHaveTextContent("Reviews5");
    expect(screen.getByText("5 waiting on you")).toBeInTheDocument();

    click(within(line() as HTMLElement).getByRole("button", { name: "Show them" }));
    expect(rows(reviews)).toHaveLength(5);
    expect(line()).toHaveTextContent("5 reviews: 3 from today and 2 older ones that still wait on you");
    // Each older one says when it ran.
    const detail = (pr: number) => reviews.querySelector(`[data-row$="Z-${pr}"] .w-row-detail`)!.textContent;
    expect([detail(41), detail(1)]).toEqual(["widgets#41 · @alex · 1 finding · Jul 24", "widgets#1 · @alex · 1 finding"]);
    click(within(line() as HTMLElement).getByRole("button", { name: "Leave the older ones out" }));
    expect(rows(reviews)).toHaveLength(3);

    await pickSpan("Today", "Last 7 days");
    await waitFor(() => expect(line()).toHaveTextContent("5 reviews from the last 7 days"));
    expect(host.calls("reviews").at(-1)).toEqual(["--since", new Date(2031, 6, 21).toISOString()]);
    expect(line()).toHaveTextContent("· 1 older one still waits on you");
    await pickSpan("Last 7 days", "Last 30 days");
    await waitFor(() => expect(line()).toHaveTextContent(/^6 reviews from the last 30 days$/));
    await pickSpan("Last 30 days", "All time");
    await waitFor(() => expect(line()).toHaveTextContent(/^6 reviews$/));
    expect(host.calls("reviews").at(-1)).toEqual([]);
    // Past reviews follows the same span.
    click(tab("Past reviews"));
    expect(await screen.findByText("No past reviews")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "All time" })).toBeInTheDocument();
  });

  it("offers a wider span when today has nothing, and says nothing matches a search", async () => {
    const host = renderWithFakeHost({ openOnReady: "/", status: statusOf(review(51, at(25, 10), { skipped_by_user: true, needs_you: false }, { group: "done", dot: "idle" })) });
    await screen.findByText("No reviews from today");
    click(screen.getByRole("button", { name: "Show the last 7 days" }));
    const reviews = await list();
    expect(rows(reviews)).toHaveLength(1);
    expect(host.calls("reviews").at(-1)).toEqual(["--since", new Date(2031, 6, 21).toISOString()]);
    dom.input(screen.getByRole("searchbox", { name: "Search reviews" }), { target: { value: "nothing like this" } });
    flush();
    expect(screen.getByText("No reviews match.")).toBeInTheDocument();
  });

  it("shows 50 rows, then 50 more or all of them, and starts over at 50 for a new search", async () => {
    renderWithFakeHost({ openOnReady: "/", status: statusOf(...today(120)) });
    const reviews = await list();
    expect(rows(reviews)).toHaveLength(50);
    expect(line()).toHaveTextContent("50 of 120 reviews from today");
    click(screen.getByRole("button", { name: "Show 50 more" }));
    expect(rows(reviews)).toHaveLength(100);
    expect(line()).toHaveTextContent("100 of 120 reviews from today");
    expect(screen.queryByRole("button", { name: /^Show all/ })).not.toBeInTheDocument();
    click(screen.getByRole("button", { name: "Show 20 more" }));
    expect(rows(reviews)).toHaveLength(120);
    expect(line()).toHaveTextContent(/^120 reviews from today$/);
    expect(screen.queryByRole("button", { name: /^Show \d+ more/ })).not.toBeInTheDocument();

    dom.input(screen.getByRole("searchbox", { name: "Search reviews" }), { target: { value: "Change" } });
    flush();
    expect(rows(reviews)).toHaveLength(50);
    click(screen.getByRole("button", { name: "Show all 120" }));
    expect(rows(reviews)).toHaveLength(120);
    // j and k step through the rows shown: k from none selects the last row shown.
    dom.input(screen.getByRole("searchbox", { name: "Search reviews" }), { target: { value: "" } });
    flush();
    (document.activeElement as HTMLElement).blur();
    press("k");
    expect(reviews.querySelector("[data-selected]")).toBe(rows(reviews)[49]);
  });
});

describe("acting on many selected reviews at once", () => {
  beforeEach(() => vi.useFakeTimers({ toFake: ["Date"], now: NOW }));
  afterEach(() => vi.useRealTimers());

  it("selects every row shown, then all that match, and removes them with one call after a confirmation that counts them, with Undo", async () => {
    const host = renderWithFakeHost({ openOnReady: "/", status: statusOf(...today(120)) });
    const reviews = await list();
    click(screen.getByRole("checkbox", { name: "Select every review shown" }));
    expect(bar()).toHaveTextContent("50 selected");
    click(within(bar()!).getByRole("button", { name: "Select all 120" }));
    expect(bar()).toHaveTextContent("120 selected");
    expect(within(bar()!).queryByRole("button", { name: /^Select all/ })).not.toBeInTheDocument();

    click(await enabled(() => within(bar()!).getByRole("button", { name: "Remove from the list" })));
    const ask = await screen.findByRole("alertdialog", { name: "Remove 120 reviews from the list?" });
    expect(ask).toHaveTextContent("They move to Past reviews, where Restore puts them back");
    // Escape cancels the confirmation first, and only then clears the selection.
    press("Escape");
    await waitFor(() => expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument());
    expect(bar()).toHaveTextContent("120 selected");
    expect(host.calls("remove")).toEqual([]);

    click(within(bar()!).getByRole("button", { name: "Remove from the list" }));
    click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Remove 120 reviews" }));
    expect(await screen.findByRole("status")).toHaveTextContent("Removed 120 reviews from the list.");
    expect(host.calls("remove")).toHaveLength(1);
    expect(host.calls("remove")[0]).toHaveLength(240);
    await waitFor(() => expect(screen.getByText("No reviews from today")).toBeInTheDocument());
    expect(bar()).toBeNull();

    click(await enabled(() => within(screen.getByRole("status")).getByRole("button", { name: "Undo" })));
    await waitFor(() => expect(rows(reviews)).toHaveLength(50));
    expect(host.calls("remove")[1].at(-1)).toBe("--undo");
    expect(host.calls("remove")).toHaveLength(2);
  });

  it("retries the reviews it fits with one call, says which failed and why, and leaves a running review alone and selected", async () => {
    const running = review(90, at(27, 11, 30), { outcome: "running", ended_at: null, needs_you: false, verdict: null }, { group: "reviewing", dot: "running", actions: ["skip"], detail: "widgets#90 · @alex · reviewing since 11:30 AM" });
    const host = renderWithFakeHost({
      openOnReady: "/",
      status: statusOf(...today(3), running),
      refuse: (action, [run]) => (action === "retry" && run.endsWith("-2") ? "whooper-retry: gh can't reach GitHub" : null),
    });
    const reviews = await list();
    press("a", { metaKey: true });
    expect(bar()).toHaveTextContent("4 selected");
    expect(within(bar()!).getAllByRole("button").map((b) => b.textContent)).toEqual(["Skip", "Remove from the list", "Retry", "Clear"]);
    click(await enabled(() => within(bar()!).getByRole("button", { name: "Retry" })));
    expect(await screen.findByRole("status")).toHaveTextContent(
      "Queued another review of 2 pull requests. Left “Change number 90” alone: still running.",
    );
    expect(screen.getByRole("alert")).toHaveTextContent("“Change number 2”: whooper-retry: gh can't reach GitHub");
    expect(host.calls("retry")).toHaveLength(1);
    expect(host.calls("retry")[0].filter((arg) => arg !== "--item")).toHaveLength(3);
    expect(bar()).toHaveTextContent("2 selected");

    // A removal of more than one says in its confirmation which selected review stays.
    press("Escape");
    for (const title of ["Change number 1", "Change number 3", "Change number 90"])
      click(within(reviews).getByRole("checkbox", { name: `Select ${title}` }));
    click(await enabled(() => within(bar()!).getByRole("button", { name: "Remove from the list" })));
    const ask = await screen.findByRole("alertdialog", { name: "Remove 2 reviews from the list?" });
    expect(ask).toHaveTextContent("1 other selected review stays, since Remove from the list doesn't apply to it.");
    click(within(ask).getByRole("button", { name: "Remove 2 reviews" }));
    expect(await screen.findByRole("status")).toHaveTextContent("Removed 2 reviews from the list. Left “Change number 90” alone: still running.");
    await waitFor(() => expect(rows(reviews)).toHaveLength(2));
    expect(bar()).toHaveTextContent("1 selected");
  });

  it("selects one review from its ⋯ menu, which shows every row's checkbox, and skips one without asking first", async () => {
    const host = renderWithFakeHost({ openOnReady: "/", status: statusOf(...today(3)) });
    await list();
    click(screen.getByRole("button", { name: "Actions for Change number 2" }));
    const select = await screen.findByRole("menuitem", { name: "Select" });
    await waitFor(() => expect(screen.getByRole("menu")).toBeVisible());
    click(select);
    await waitFor(() => expect(bar()).toHaveTextContent("1 selected"));
    click(await enabled(() => within(bar()!).getByRole("button", { name: "Skip" })));
    expect(await screen.findByRole("status")).toHaveTextContent("Skipped “Change number 2”.");
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
    expect(host.calls("skip")).toEqual([[expect.stringMatching(/Z-2$/)]]);
  });
});
