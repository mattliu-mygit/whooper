import { fireEvent as dom, screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { StatusItem, StatusReview, WhooperStatus } from "./protocol";
import { renderWithFakeHost } from "./test/connect";
import { usePageCss } from "./test/layout";

// The span of time the Reviews and Past reviews lists show, their sections, one per status, which
// count and page their rows on their own, and acting on all of a section's reviews or on reviews
// selected across sections, on invented reviews dated in the machine's own zone, so that "today" is
// the same day wherever the tests run.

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

/** Review pr as one of each group's, from pr seconds after 8 this morning, so a higher PR number is newer. */
const morning = (pr: number) => new Date(2031, 6, 27, 8, 0, pr);
const ready = (pr: number) =>
  review(pr, morning(pr), { verdict: "approve_once_ci_passes", safe_to_approve: true }, { group: "ready", dot: "success" });
const look = (pr: number) => review(pr, morning(pr));
const failed = (pr: number) =>
  review(pr, morning(pr), { outcome: "failed", verdict: null }, { group: "failed", dot: "error", detail: `widgets#${pr} · @alex · The review ran past its time limit` });
const running = (pr: number) =>
  review(pr, morning(pr), { outcome: "running", ended_at: null, needs_you: false, verdict: null },
    { group: "reviewing", dot: "running", actions: ["skip"], detail: `widgets#${pr} · @alex · reviewing since 8:00 AM` });
const queued = (pr: number) =>
  review(pr, morning(pr), { outcome: "waiting", ended_at: null, needs_you: false, verdict: null },
    { group: "reviewing", dot: "idle", detail: `widgets#${pr} · @alex · waiting for the next round` });
const done = (pr: number) =>
  review(pr, morning(pr), { skipped_by_user: true, needs_you: false }, { group: "done", dot: "idle", actions: ["retry", "remove"], detail: `widgets#${pr} · @alex · skipped` });

/** count reviews of one kind, PR numbers from first up. */
const many = (kind: (pr: number) => [StatusReview, StatusItem], first: number, count: number) => Array.from({ length: count }, (_, i) => kind(first + i));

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

/** A section's list of rows, by the section's name, once it shows. */
const list = (name: string) => screen.findByRole("list", { name });
/** The rows of the tab shown, section after section. */
const allRows = () => [...document.querySelectorAll<HTMLElement>("[data-row]")];
const rows = (element: HTMLElement) => within(element).queryAllByRole("listitem");
const titles = (element: ParentNode) => [...element.querySelectorAll(".w-row-title")].map((title) => title.textContent);
/** The names and counts of the sections shown, in order. */
const headings = () => [...document.querySelectorAll(".w-section-title")].map((heading) => heading.textContent);
const section = (name: string) => document.querySelector<HTMLElement>(`[data-section="${name}"]`)!;
const line = () => document.querySelector(".w-list-line")!;
const bar = () => screen.queryByRole("region", { name: "Selected reviews" });
const barButtons = () => within(bar()!).getAllByRole("button").map((button) => button.textContent);
const tab = (name: string) => within(screen.getByRole("navigation", { name: "Whooper" })).getByRole("button", { name: new RegExp(`^${name}`) });
const rowBox = (title: string) => screen.getByRole("checkbox", { name: `Select ${title}` });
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
/** Opens a section's ⋯ menu and returns its items' labels. */
async function sectionMenu(name: string): Promise<string[]> {
  click(screen.getByRole("button", { name: `Actions for ${name}` }));
  const items = await screen.findAllByRole("menuitem");
  await waitFor(() => expect(screen.getByRole("menu")).toBeVisible());
  return items.map((item) => item.textContent ?? "");
}
/** Waits until the notice of what the last action did says text. */
const said = (text: string | RegExp) => waitFor(() => expect(screen.getByRole("status")).toHaveTextContent(text));
/** The block that keeps element in view while the list scrolls: the nearest element, element or one
 * around it, that sticks, which must sit right in the tab's body that scrolls, so it sticks for the
 * whole list. jsdom lays nothing out, so this reads the CSS rules that do it; the page's CSS must be in. */
function stuckIn(element: Element): Element {
  for (let at: Element | null = element; at; at = at.parentElement) {
    if (getComputedStyle(at).position !== "sticky") continue;
    expect(getComputedStyle(at.parentElement!).overflowY).toBe("auto");
    return at;
  }
  throw new Error("nothing around the element sticks");
}
/** Chooses item from the ⋯ menu that is open, once the hold after the last action lets it. */
async function choose(item: string) {
  const choice = await screen.findByRole("menuitem", { name: item });
  await waitFor(() => expect(choice).not.toHaveAttribute("data-disabled"), { timeout: 2_000 });
  click(choice);
}

describe("the span the lists show, and their counts", () => {
  beforeEach(() => vi.useFakeTimers({ toFake: ["Date"], now: NOW }));
  afterEach(() => vi.useRealTimers());

  it("shows today's reviews first, counts the older ones that still wait on you, and widens to 7 days, 30 days, or all time", async () => {
    const waits = review(41, at(24, 10));
    const old = review(42, at(20, 9), { outcome: "failed", verdict: null }, { group: "failed", dot: "error", detail: "widgets#42 · @alex · The review ran past its time limit" });
    const skipped = review(43, at(23, 10), { skipped_by_user: true, needs_you: false }, { group: "done", dot: "idle", actions: ["retry", "remove"] });
    const host = renderWithFakeHost({ openOnReady: "/", status: statusOf(...today(3), waits, old, skipped) });
    await list("Needs a look");
    expect(host.calls("reviews")).toEqual([["--since", new Date(2031, 6, 27).toISOString()]]);
    expect(allRows()).toHaveLength(3);
    expect(line()).toHaveTextContent("3 reviews from today · 2 older ones still wait on you");
    // The tab counts every review that waits on you, however old.
    expect(tab("Reviews")).toHaveTextContent("Reviews5");
    expect(screen.getByText("5 waiting on you")).toBeInTheDocument();

    // The older ones join their sections.
    click(within(line() as HTMLElement).getByRole("button", { name: "Show them" }));
    expect(headings()).toEqual(["Needs a look · 4", "Review failed · 1"]);
    expect(line()).toHaveTextContent("5 reviews: 3 from today and 2 older ones that still wait on you");
    // Each older one says when it ran.
    const detail = (pr: number) => document.querySelector(`[data-row$="Z-${pr}"] .w-row-detail`)!.textContent;
    expect([detail(41), detail(1)]).toEqual(["widgets#41 · @alex · 1 finding · Jul 24", "widgets#1 · @alex · 1 finding"]);
    click(within(line() as HTMLElement).getByRole("button", { name: "Leave the older ones out" }));
    expect(headings()).toEqual(["Needs a look · 3"]);

    await pickSpan("Today", "Last 7 days");
    await waitFor(() => expect(line()).toHaveTextContent("5 reviews from the last 7 days"));
    expect(host.calls("reviews").at(-1)).toEqual(["--since", new Date(2031, 6, 21).toISOString()]);
    expect(line()).toHaveTextContent("· 1 older one still waits on you");
    expect(headings()).toEqual(["Needs a look · 4", "Done · 1"]);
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
    expect(rows(await list("Done"))).toHaveLength(1);
    expect(host.calls("reviews").at(-1)).toEqual(["--since", new Date(2031, 6, 21).toISOString()]);
    dom.input(screen.getByRole("searchbox", { name: "Search reviews" }), { target: { value: "nothing like this" } });
    flush();
    expect(screen.getByText("No reviews match.")).toBeInTheDocument();
  });
});

describe("the sections, one per status", () => {
  beforeEach(() => vi.useFakeTimers({ toFake: ["Date"], now: NOW }));
  afterEach(() => vi.useRealTimers());

  it("puts each review in its group's section, those that wait on you first and each newest first, counts them, and folds one on a click", async () => {
    renderWithFakeHost({
      openOnReady: "/",
      status: statusOf(done(1), running(2), look(3), failed(4), ready(5), queued(6), look(7), done(8), ready(9), look(10)),
    });
    await list("Ready to approve");
    // No review waits on a cause that stops every review, so Waiting has no section.
    expect(headings()).toEqual(["Ready to approve · 2", "Needs a look · 3", "Review failed · 1", "Reviewing · 2", "Done · 2"]);
    expect(titles(section("ready"))).toEqual(["Change number 9", "Change number 5"]);
    expect(titles(section("look"))).toEqual(["Change number 10", "Change number 7", "Change number 3"]);
    expect(titles(section("reviewing"))).toEqual(["Change number 6", "Change number 2"]);
    // A row says no status of its own: its section's header does, with the status's dot.
    expect(section("ready").querySelector(".w-row")).toHaveTextContent(/^Change number 9widgets#9 · @alex · 1 finding$/);
    expect(section("ready").querySelector(".w-section-head .pt-status-dot")).toHaveAttribute("data-status", "success");

    const fold = screen.getByRole("button", { name: "Needs a look · 3" });
    expect(fold).toHaveAttribute("aria-expanded", "true");
    click(fold);
    expect(fold).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByRole("list", { name: "Needs a look" })).not.toBeInTheDocument();
    expect(headings()).toContain("Needs a look · 3");
    click(fold);
    expect(rows(await list("Needs a look"))).toHaveLength(3);
  });

  it("pages each section on its own: 50 rows, then 50 more or all of them, starting over at 50 for a new search", async () => {
    renderWithFakeHost({ openOnReady: "/", status: statusOf(...many(ready, 1, 3), ...many(look, 100, 60), ...many(done, 200, 120)) });
    const looks = await list("Needs a look");
    const dones = await list("Done");
    expect([rows(await list("Ready to approve")), rows(looks), rows(dones)].map((r) => r.length)).toEqual([3, 50, 50]);
    // The line counts every review, those past each section's first 50 among them.
    expect(line()).toHaveTextContent(/^183 reviews from today$/);
    expect(headings()).toEqual(["Ready to approve · 3", "Needs a look · 60", "Done · 120"]);
    expect(within(section("ready")).queryByRole("button", { name: /^Show / })).not.toBeInTheDocument();
    expect(within(section("look")).getAllByRole("button", { name: /^Show / }).map((b) => b.textContent)).toEqual(["Show 10 more"]);
    expect(within(section("done")).getAllByRole("button", { name: /^Show / }).map((b) => b.textContent)).toEqual(["Show 50 more", "Show all 120"]);

    click(within(section("done")).getByRole("button", { name: "Show 50 more" }));
    expect([rows(looks), rows(dones)].map((r) => r.length)).toEqual([50, 100]);
    expect(within(section("done")).getAllByRole("button", { name: /^Show / }).map((b) => b.textContent)).toEqual(["Show 20 more"]);
    click(within(section("look")).getByRole("button", { name: "Show 10 more" }));
    expect([rows(looks), rows(dones)].map((r) => r.length)).toEqual([60, 100]);
    expect(within(section("look")).queryByRole("button", { name: /^Show / })).not.toBeInTheDocument();

    dom.input(screen.getByRole("searchbox", { name: "Search reviews" }), { target: { value: "Change" } });
    flush();
    expect([rows(looks), rows(dones)].map((r) => r.length)).toEqual([50, 50]);
    click(within(section("done")).getByRole("button", { name: "Show all 120" }));
    expect(rows(dones)).toHaveLength(120);
  });

  it("selects every review of a section with its checkbox, those on later pages too, and unselects them with it", async () => {
    renderWithFakeHost({ openOnReady: "/", status: statusOf(...many(look, 100, 2), ...many(done, 200, 120)) });
    const dones = await list("Done");
    const all = screen.getByRole("checkbox", { name: "Select all 120 in Done" });
    click(all);
    expect(bar()).toHaveTextContent("120 selected in Done");
    expect(all).toBeChecked();
    // Unselecting one leaves the section's checkbox half checked; a click then selects every review again.
    click(within(dones).getAllByRole("checkbox")[0]);
    expect(bar()).toHaveTextContent("119 selected in Done");
    expect(all).not.toBeChecked();
    expect((all as HTMLInputElement).indeterminate).toBe(true);
    click(all);
    expect(bar()).toHaveTextContent("120 selected in Done");
    expect((all as HTMLInputElement).indeterminate).toBe(false);
    // The rows past the first 50 were selected too.
    click(within(section("done")).getByRole("button", { name: "Show all 120" }));
    expect(within(dones).getAllByRole("checkbox").filter((box) => (box as HTMLInputElement).checked)).toHaveLength(120);
    // Another section's checkbox adds its reviews.
    click(screen.getByRole("checkbox", { name: "Select all 2 in Needs a look" }));
    expect(bar()).toHaveTextContent("122 selected in 2 sections");
    click(all);
    expect(bar()).toHaveTextContent("2 selected in Needs a look");
    expect(within(dones).getAllByRole("checkbox").filter((box) => (box as HTMLInputElement).checked)).toHaveLength(0);
  });

  it("acts on all of a section's reviews from its menu, saying how many each action fits, and leaves the selection elsewhere alone", async () => {
    const host = renderWithFakeHost({ openOnReady: "/", status: statusOf(look(1), ...many(failed, 10, 3), running(20), queued(21), ...many(done, 200, 120)) });
    await list("Review failed");
    click(rowBox("Change number 1"));
    expect(bar()).toHaveTextContent("1 selected in Needs a look");

    expect(await sectionMenu("Review failed")).toEqual(["Skip all 3", "Remove all 3 from the list", "Rerun all 3"]);
    await choose("Rerun all 3");
    await said(/^Queued 3 reruns\.$/);
    expect(host.calls("retry")).toEqual([["--item", expect.stringMatching(/Z-12$/), "--item", expect.stringMatching(/Z-11$/), "--item", expect.stringMatching(/Z-10$/)]]);

    // A running review fits Skip alone, so Remove runs on the other review only, without asking first.
    expect(await sectionMenu("Reviewing")).toEqual(["Skip all 2", "Remove 1 of 2 from the list", "Rerun 1 of 2"]);
    await choose("Remove 1 of 2 from the list");
    await said("Removed “Change number 21” from the list. Left “Change number 20” alone: still running.");
    expect(host.calls("remove")).toEqual([[expect.stringMatching(/Z-21$/)]]);

    // Done's reviews were skipped, so its menu also undoes the skips. Removing more than one asks
    // first, with how many; Escape cancels.
    expect(await sectionMenu("Done")).toEqual(["Undo skip for all 120", "Remove all 120 from the list", "Rerun all 120"]);
    await choose("Remove all 120 from the list");
    const ask = await screen.findByRole("alertdialog", { name: "Remove 120 reviews from the list?" });
    expect(ask).toHaveTextContent("They move to Past reviews, where Restore puts them back");
    press("Escape");
    await waitFor(() => expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument());
    expect(host.calls("remove")).toHaveLength(1);
    click(screen.getByRole("button", { name: "Actions for Done" }));
    await choose("Remove all 120 from the list");
    click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Remove 120 reviews" }));
    await said(/^Removed 120 reviews from the list\.Undo$/);
    expect(host.calls("remove")[1]).toHaveLength(240);
    await waitFor(() => expect(headings()).not.toContain("Done · 120"));
    // The review selected before stays selected through every section's action.
    expect(bar()).toHaveTextContent("1 selected in Needs a look");

    click(await enabled(() => within(screen.getByRole("status")).getByRole("button", { name: "Undo" })));
    await waitFor(() => expect(headings()).toContain("Done · 120"));
    expect(host.calls("remove")[2].at(-1)).toBe("--undo");
    expect(host.calls("remove")[2]).toHaveLength(241);
  });

  it("selects reviews across sections, and runs each action the bar offers on the ones it fits with one call, keeping the rest and the failed ones selected", async () => {
    const host = renderWithFakeHost({
      openOnReady: "/",
      status: statusOf(ready(1), ready(2), look(3), look(4), running(90)),
      refuse: (action, [run]) => (action === "retry" && run.endsWith("Z-3") ? "whooper-rerun: gh can't reach GitHub" : null),
    });
    await list("Ready to approve");
    press("j");
    press("x");
    for (const title of ["Change number 3", "Change number 4", "Change number 90"]) click(rowBox(title));
    expect(bar()).toHaveTextContent("4 selected in 3 sections");
    expect(barButtons()).toEqual(["Skip all 4", "Remove 3 of 4 from the list", "Rerun 3 of 4", "Clear"]);

    click(await enabled(() => within(bar()!).getByRole("button", { name: "Rerun 3 of 4" })));
    await said("Queued 2 reruns. Left “Change number 90” alone: still running.");
    expect(screen.getByRole("alert")).toHaveTextContent("“Change number 3”: whooper-rerun: gh can't reach GitHub");
    expect(host.calls("retry")).toEqual([["--item", expect.stringMatching(/Z-2$/), "--item", expect.stringMatching(/Z-4$/), "--item", expect.stringMatching(/Z-3$/)]]);
    // The one that failed and the one Rerun left alone stay selected; the others don't.
    expect(bar()).toHaveTextContent("2 selected in 2 sections");
    expect([rowBox("Change number 2"), rowBox("Change number 3"), rowBox("Change number 4"), rowBox("Change number 90")].map((box) => (box as HTMLInputElement).checked)).toEqual([
      false,
      true,
      false,
      true,
    ]);

    // A removal of more than one says in its confirmation which selected review stays.
    click(rowBox("Change number 1"));
    expect(barButtons()).toEqual(["Skip all 3", "Remove 2 of 3 from the list", "Rerun 2 of 3", "Clear"]);
    click(await enabled(() => within(bar()!).getByRole("button", { name: "Remove 2 of 3 from the list" })));
    const ask = await screen.findByRole("alertdialog", { name: "Remove 2 reviews from the list?" });
    expect(ask).toHaveTextContent("1 other review stays, since Remove from the list doesn't apply to it.");
    click(within(ask).getByRole("button", { name: "Remove 2 reviews" }));
    await said("Removed 2 reviews from the list. Left “Change number 90” alone: still running.");
    await waitFor(() => expect(headings()).toEqual(["Ready to approve · 1", "Needs a look · 1", "Reviewing · 1"]));
    expect(bar()).toHaveTextContent("1 selected in Reviewing");
  });

  it("selects one review from its ⋯ menu, which shows every row's checkbox, and skips one without asking first", async () => {
    const host = renderWithFakeHost({ openOnReady: "/", status: statusOf(...today(3)) });
    await list("Needs a look");
    click(screen.getByRole("button", { name: "Actions for Change number 2" }));
    const select = await screen.findByRole("menuitem", { name: "Select" });
    await waitFor(() => expect(screen.getByRole("menu")).toBeVisible());
    click(select);
    await waitFor(() => expect(bar()).toHaveTextContent("1 selected in Needs a look"));
    click(await enabled(() => within(bar()!).getByRole("button", { name: "Skip" })));
    expect(await screen.findByRole("status")).toHaveTextContent("Skipped “Change number 2”.");
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
    expect(host.calls("skip")).toEqual([[expect.stringMatching(/Z-2$/)]]);
  });

  it("moves with j and k across the sections, past a folded one, toggles with x, selects all shown with ⌘A, clears with Escape, and opens with Enter", async () => {
    const host = renderWithFakeHost({ openOnReady: "/", status: statusOf(ready(1), ready(2), look(3), look(4), ...many(done, 10, 60)) });
    await list("Ready to approve");
    const selected = () => document.querySelector("[data-selected] .w-row-title")?.textContent;
    click(screen.getByRole("button", { name: "Needs a look · 2" }));
    press("j");
    press("j");
    expect(selected()).toBe("Change number 1");
    // The next row is Done's first, past folded Needs a look.
    press("j");
    expect(selected()).toBe("Change number 69");
    press("k");
    expect(selected()).toBe("Change number 1");
    press("x");
    expect(bar()).toHaveTextContent("1 selected in Ready to approve");
    press("x");
    expect(bar()).toBeNull();
    // k from the first row goes around to Done's 50th, the last row shown.
    press("k");
    press("k");
    expect(selected()).toBe("Change number 20");

    // ⌘A selects every row shown: not the folded section's, nor Done's past its first 50.
    press("a", { metaKey: true });
    expect(bar()).toHaveTextContent("52 selected in 2 sections");
    press("Escape");
    expect(bar()).toBeNull();

    (document.activeElement as HTMLElement).blur();
    press("Enter");
    await waitFor(() => expect(host.calls("show-review")).toEqual([[expect.stringMatching(/Z-20$/)]]));
  });

  it("keeps what an action did, its Undo, and why any of it failed in view with the list's line, wherever the list scrolled to", async () => {
    const removeCss = usePageCss();
    try {
      renderWithFakeHost({
        openOnReady: "/",
        status: statusOf(...many(look, 1, 2), ...many(failed, 10, 3), ...many(done, 200, 60)),
        refuse: (action, [run]) => (action === "skip" && run.endsWith("Z-11") ? "whooper-skip: no run directory names this run" : null),
      });
      await list("Review failed");
      click(screen.getByRole("checkbox", { name: "Select all 3 in Review failed" }));
      click(await enabled(() => within(bar()!).getByRole("button", { name: "Skip all 3" })));
      await said(/^Skipped 2 reviews\.Undo$/);
      expect(screen.getByRole("alert")).toHaveTextContent("“Change number 11”: whooper-skip: no run directory names this run");
      // One block sticks at the top of the tab's body: the line, which now holds the review that failed,
      // the notice with its Undo, and why it failed. The rows scroll under it.
      const stuck = stuckIn(screen.getByRole("status"));
      expect(stuckIn(bar()!)).toBe(stuck);
      expect(stuckIn(screen.getByRole("alert"))).toBe(stuck);
      expect(stuck).toContainElement(within(screen.getByRole("status")).getByRole("button", { name: "Undo" }));
      expect(stuck).not.toContainElement(document.querySelector<HTMLElement>(".w-sections"));
    } finally {
      removeCss();
    }
  });
});
