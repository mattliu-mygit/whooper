import { fireEvent as dom, screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { manyReviews, PLAIN_REVIEW } from "./fixtures";
import type { StatusItem, StatusReview, StatusWithReviews } from "./protocol";
import { renderWithFakeHost } from "./test/connect";
import { usePageCss } from "./test/layout";
import { getStatus } from "./test/status";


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
    { ...PLAIN_REVIEW, run_id: runId, repo: "example-org/widgets", pr, title, author: "alex", url: `https://github.com/example-org/widgets/pull/${pr}`,
      started_at: when.toISOString(), ended_at: ended, outcome: "reviewed", verdict: "look_first", skipped: false, findings: 1,
      safe_to_approve: false, submitted: null, needs_you: true, cause: null, head_sha: "1111111", pr_head_sha: "1111111",
      hold: null, removed_by_user: false, ...fields },
    { id: runId, group: "look", title, detail: `widgets#${pr} · @alex · 1 finding`, dot: "attention", project: null, updated_at: ended,
      route: `/reviews/${runId}`, actions: ["rerun", "park", "remove"], ...item },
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
    { group: "reviewing", dot: "running", actions: ["park"], detail: `widgets#${pr} · @alex · reviewing since 8:00 AM` });
const queued = (pr: number) =>
  review(pr, morning(pr), { outcome: "waiting", ended_at: null, needs_you: false, verdict: null },
    { group: "reviewing", dot: "idle", detail: `widgets#${pr} · @alex · waiting for the next round` });
const parked = (pr: number) =>
  review(pr, morning(pr), { hold: "parked", needs_you: false }, { group: "parked", dot: "idle", actions: ["rerun", "remove"], detail: `widgets#${pr} · @alex · parked` });

/** count reviews of one kind, PR numbers from first up. */
const many = (kind: (pr: number) => [StatusReview, StatusItem], first: number, count: number) => Array.from({ length: count }, (_, i) => kind(first + i));

/** The status the fake host starts from: these reviews, newest first, and no cause that stops them. */
function statusOf(...pairs: [StatusReview, StatusItem | null][]): Partial<StatusWithReviews> {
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
const tab = (name: string) => within(screen.getByRole("navigation", { name: "Wooper" })).getByRole("button", { name: new RegExp(`^${name}`) });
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
/** Closes the ⋯ menu that is open with Escape. */
async function closeMenu() {
  press("Escape");
  await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
}
/** The link in a section's header, by the section's group, or null when it has none. */
const link = (id: string) => section(id).querySelector<HTMLElement>(".w-section-head .w-link");
/** Waits until the notice of what the last action did says text. */
const said = (text: string | RegExp) => waitFor(() => expect(getStatus()).toHaveTextContent(text));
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
    const skipped = review(43, at(23, 10), { hold: "parked", needs_you: false }, { group: "parked", dot: "idle", actions: ["rerun", "remove"] });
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
    expect(headings()).toEqual(["Needs a look · 4", "Parked · 1"]);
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

  it("counts the span's removed reviews, which Past reviews reads a page at a time and searches through Wooper", async () => {
    const removed = (pr: number) => [review(pr, morning(pr), { removed_by_user: true, needs_you: false })[0], null] as [StatusReview, null];
    const host = renderWithFakeHost({ openOnReady: "/", status: statusOf(look(1), removed(60), removed(61), removed(62)) });
    await list("Needs a look");
    // The Reviews tab's read holds no removed review, only how many.
    expect(allRows()).toHaveLength(1);
    expect(line()).toHaveTextContent(/^1 review from today · 3 removed$/);
    click(within(line() as HTMLElement).getByRole("button", { name: "3 removed" }));
    await list("Removed");
    const midnight = new Date(2031, 6, 27).toISOString();
    expect(host.calls("reviews").at(-1)).toEqual(["--past", "--since", midnight, "--limit", "50"]);
    expect(titles(document)).toEqual(["Change number 62", "Change number 61", "Change number 60"]);
    // A search reads once, a moment after the last keystroke, and shows what Wooper found.
    const box = screen.getByRole("searchbox", { name: "Search past reviews" });
    dom.input(box, { target: { value: "number 6" } });
    dom.input(box, { target: { value: "number 61" } });
    await waitFor(() => expect(titles(document)).toEqual(["Change number 61"]));
    expect(host.calls("reviews").filter((args) => args.includes("--query"))).toEqual([["--past", "--since", midnight, "--query", "number 61", "--limit", "50"]]);
    expect(line()).toHaveTextContent("1 past review from today matches “number 61”");
  });

  it("keeps the span's rows while the read of a wider span runs, busy, then shows the wider span's", async () => {
    let held = false;
    let release = () => {};
    const parkedOne = review(43, at(24, 10), { hold: "parked", needs_you: false }, { group: "parked", dot: "idle", actions: ["rerun", "remove"] });
    renderWithFakeHost({
      openOnReady: "/",
      status: statusOf(...today(3), parkedOne),
      wait: (action) => (action === "reviews" && held ? new Promise<void>((go) => (release = go)) : undefined),
    });
    await list("Needs a look");
    held = true;
    await pickSpan("Today", "Last 7 days");
    const body = () => document.querySelector(".w-tab-body")!;
    await waitFor(() => expect(body()).toHaveAttribute("aria-busy", "true"));
    expect(allRows()).toHaveLength(3);
    expect(line()).toHaveTextContent(/^3 reviews from today$/);
    release();
    await waitFor(() => expect(line()).toHaveTextContent(/^4 reviews from the last 7 days$/));
    expect(body()).not.toHaveAttribute("aria-busy");
  });

  it("offers a wider span when today has nothing, and says nothing matches a search", async () => {
    const host = renderWithFakeHost({ openOnReady: "/", status: statusOf(review(51, at(25, 10), { hold: "parked", needs_you: false }, { group: "parked", dot: "idle" })) });
    await screen.findByText("No reviews from today");
    click(screen.getByRole("button", { name: "Show the last 7 days" }));
    expect(rows(await list("Parked"))).toHaveLength(1);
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
      status: statusOf(parked(1), running(2), look(3), failed(4), ready(5), queued(6), look(7), parked(8), ready(9), look(10)),
    });
    await list("Ready to approve");
    // No review waits on a cause that stops every review, so Waiting has no section.
    expect(headings()).toEqual(["Ready to approve · 2", "Needs a look · 3", "Review failed · 1", "Reviewing · 1 · 1 queued", "Parked · 2"]);
    expect(titles(section("ready"))).toEqual(["Change number 9", "Change number 5"]);
    expect(titles(section("look"))).toEqual(["Change number 10", "Change number 7", "Change number 3"]);
    // Reviewing lists the review that runs first, then the one that waits to start.
    expect(titles(section("reviewing"))).toEqual(["Change number 2", "Change number 6"]);
    // A row says no status of its own: its section's header does, with the status's dot.
    expect(section("ready").querySelector(".w-row")).toHaveTextContent(/^Change number 9widgets#9 · @alex · 1 finding$/);
    expect(section("ready").querySelector(".w-section-head .pt-status-dot")).toHaveAttribute("data-status", "success");
    // A title a narrow pane cuts short shows whole as the row's tooltip.
    expect(section("ready").querySelector(".w-row-title")).toHaveAttribute("title", "Change number 9");

    const fold = screen.getByRole("button", { name: "Needs a look · 3" });
    expect(fold).toHaveAttribute("aria-expanded", "true");
    click(fold);
    expect(fold).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByRole("list", { name: "Needs a look" })).not.toBeInTheDocument();
    expect(headings()).toContain("Needs a look · 3");
    click(fold);
    expect(rows(await list("Needs a look"))).toHaveLength(3);
  });

  it("pages each section on its own: 10 rows, then Show 50 more, or as many as are left, until all show, or Show all, starting over at 10 for a new search", async () => {
    renderWithFakeHost({ openOnReady: "/", status: statusOf(...many(ready, 1, 3), ...many(look, 100, 14), ...many(parked, 200, 120)) });
    const looks = await list("Needs a look");
    const dones = await list("Parked");
    const more = (name: string) => within(section(name)).queryAllByRole("button", { name: /^Show / }).map((b) => b.textContent);
    expect([rows(await list("Ready to approve")), rows(looks), rows(dones)].map((r) => r.length)).toEqual([3, 10, 10]);
    // The line counts every review, those past each section's first 10 among them.
    expect(line()).toHaveTextContent(/^137 reviews from today$/);
    expect(headings()).toEqual(["Ready to approve · 3", "Needs a look · 14", "Parked · 120"]);
    expect(more("ready")).toEqual([]);
    // Show N more says how many it adds: 50, or what is left when that is fewer. Show all comes only
    // while it shows more than Show N more would.
    expect(more("look")).toEqual(["Show 4 more"]);
    expect(more("parked")).toEqual(["Show 50 more", "Show all 120"]);

    click(within(section("parked")).getByRole("button", { name: "Show 50 more" }));
    expect([rows(looks), rows(dones)].map((r) => r.length)).toEqual([10, 60]);
    expect(more("parked")).toEqual(["Show 50 more", "Show all 120"]);
    click(within(section("parked")).getByRole("button", { name: "Show 50 more" }));
    expect(rows(dones)).toHaveLength(110);
    expect(more("parked")).toEqual(["Show 10 more"]);
    click(within(section("parked")).getByRole("button", { name: "Show 10 more" }));
    expect(rows(dones)).toHaveLength(120);
    expect(more("parked")).toEqual([]);
    click(within(section("look")).getByRole("button", { name: "Show 4 more" }));
    expect([rows(looks), rows(dones)].map((r) => r.length)).toEqual([14, 120]);
    expect(more("look")).toEqual([]);

    dom.input(screen.getByRole("searchbox", { name: "Search reviews" }), { target: { value: "Change" } });
    flush();
    expect([rows(looks), rows(dones)].map((r) => r.length)).toEqual([10, 10]);
    click(within(section("parked")).getByRole("button", { name: "Show all 120" }));
    expect(rows(dones)).toHaveLength(120);
    expect(more("parked")).toEqual([]);
  });

  it("selects every review of a section with its checkbox, those on later pages too, and unselects them with it", async () => {
    renderWithFakeHost({ openOnReady: "/", status: statusOf(...many(look, 100, 2), ...many(parked, 200, 120)) });
    const dones = await list("Parked");
    const all = screen.getByRole("checkbox", { name: "Select all 120 in Parked" });
    click(all);
    expect(bar()).toHaveTextContent("120 selected in Parked");
    expect(all).toBeChecked();
    // Unselecting one leaves the section's checkbox half checked; a click then selects every review again.
    click(within(dones).getAllByRole("checkbox")[0]);
    expect(bar()).toHaveTextContent("119 selected in Parked");
    expect(all).not.toBeChecked();
    expect((all as HTMLInputElement).indeterminate).toBe(true);
    click(all);
    expect(bar()).toHaveTextContent("120 selected in Parked");
    expect((all as HTMLInputElement).indeterminate).toBe(false);
    // The rows past the first 10 were selected too.
    click(within(section("parked")).getByRole("button", { name: "Show all 120" }));
    expect(within(dones).getAllByRole("checkbox").filter((box) => (box as HTMLInputElement).checked)).toHaveLength(120);
    // Another section's checkbox adds its reviews.
    click(screen.getByRole("checkbox", { name: "Select all 2 in Needs a look" }));
    expect(bar()).toHaveTextContent("122 selected in 2 sections");
    click(all);
    expect(bar()).toHaveTextContent("2 selected in Needs a look");
    expect(within(dones).getAllByRole("checkbox").filter((box) => (box as HTMLInputElement).checked)).toHaveLength(0);
  });

  it("puts each section's most useful action in its header as a link with its count, and the other actions in its ⋯ menu", async () => {
    renderWithFakeHost({ openOnReady: "/", status: manyReviews() });
    await list("Review failed");
    /** A section's link, or null, and the items of its ⋯ menu, or none when it has no menu. */
    const offers = async (id: string, name: string) => {
      const menu = screen.queryByRole("button", { name: `Actions for ${name}` }) ? await sectionMenu(name) : [];
      if (menu.length > 0) await closeMenu();
      return { link: link(id)?.textContent ?? null, menu };
    };
    expect(await offers("ready", "Ready to approve")).toEqual({ link: null, menu: ["Park all 6", "Rerun all 6", "Remove all 6"] });
    expect(await offers("look", "Needs a look")).toEqual({ link: null, menu: ["Park all 9", "Rerun all 9", "Remove all 9"] });
    expect(await offers("failed", "Review failed")).toEqual({ link: "Rerun all 4", menu: ["Park all 4", "Remove all 4"] });
    // Two of Reviewing's three still run, which only Park fits.
    expect(await offers("reviewing", "Reviewing")).toEqual({ link: "Park all 3", menu: ["Rerun 1 of 3", "Remove 1 of 3"] });
    expect(await offers("waiting", "Waiting")).toEqual({ link: "Park all 3", menu: ["Rerun all 3", "Remove all 3"] });
    expect(await offers("done", "Done")).toEqual({ link: "Remove all 64", menu: ["Park 24 of 64", "Rerun all 64"] });

    // Past reviews' Removed restores them all from its link, which is its only action, so it has no ⋯ menu.
    click(link("done")!);
    click(within(await screen.findByRole("alertdialog", { name: "Remove 64 reviews from the list?" })).getByRole("button", { name: "Remove 64 reviews" }));
    await said(/^Removed 64 reviews from the list\.$/);
    click(tab("Past reviews"));
    await list("Removed");
    // Wooper sends them 50 at a time: the header counts all 64, and the actions run on those read.
    expect(headings()).toEqual(["Removed · 64"]);
    expect(link("removed")).toHaveTextContent(/^Restore 50 of 64 to the list$/);
    click(screen.getByRole("button", { name: "Show 14 more" }));
    await waitFor(() => expect(link("removed")).toHaveTextContent(/^Restore all 64 to the list$/));
    expect(screen.queryByRole("button", { name: /^Show \d+ more$/ })).toBeNull();
    // Rerun, the section's other action, is in its ⋯ menu.
    click(screen.getByRole("button", { name: "Actions for Removed" }));
    expect((await screen.findAllByRole("menuitem")).map((item) => item.textContent)).toContain("Rerun all 64");
    dom.keyDown(document.activeElement ?? document.body, { key: "Escape" });
    flush();
    await waitFor(() => expect(screen.queryAllByRole("menuitem")).toHaveLength(0));
    click(await enabled(() => link("removed")!));
    const ask = await screen.findByRole("alertdialog", { name: "Restore 64 reviews to the list?" });
    expect(ask).toHaveTextContent("They go back to Reviews, in their sections");
    click(within(ask).getByRole("button", { name: "Restore 64 reviews" }));
    await said(/^Restored 64 reviews to the list\.$/);
    expect(await screen.findByText("No past reviews from today")).toBeInTheDocument();
  }, 30_000);

  it("asks before a section's link runs on more than one review, saying how many and what it does, and runs the menu's actions as before, leaving the selection elsewhere alone", async () => {
    const host = renderWithFakeHost({ openOnReady: "/", status: statusOf(look(1), ...many(failed, 10, 3), running(20), queued(21), ...many(parked, 200, 120)) });
    await list("Review failed");
    click(rowBox("Change number 1"));
    expect(bar()).toHaveTextContent("1 selected in Needs a look");

    // A running review fits Park alone, so the menu's Remove runs on the other review only, without asking first.
    expect(await sectionMenu("Reviewing")).toEqual(["Rerun 1 of 2", "Remove 1 of 2"]);
    await choose("Remove 1 of 2");
    await said("Removed “Change number 21” from the list. Left “Change number 20” alone: still running.");
    expect(host.calls("remove")).toEqual([[expect.stringMatching(/Z-21$/)]]);

    // Rerun has no Undo, so its link asks first, with how many; Escape cancels.
    expect(link("failed")).toHaveTextContent(/^Rerun all 3$/);
    click(await enabled(() => link("failed")!));
    const rerun = await screen.findByRole("alertdialog", { name: "Rerun 3 reviews?" });
    expect(rerun).toHaveTextContent(
      "Wooper reviews each of their pull requests again now, at the head it has now, as many at once as it runs, and each new review replaces the one it reruns. A rerun has no Undo.",
    );
    press("Escape");
    await waitFor(() => expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument());
    expect(host.calls("rerun")).toEqual([]);
    click(link("failed")!);
    click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Rerun 3 reviews" }));
    await said(/^Queued 3 reruns; they start as slots free\.$/);
    expect(host.calls("rerun")).toEqual([["--item", expect.stringMatching(/Z-12$/), "--item", expect.stringMatching(/Z-11$/), "--item", expect.stringMatching(/Z-10$/)]]);

    // The reruns wait for slots, so their reviews move to Reviewing.
    await waitFor(() => expect(headings()).not.toContain("Review failed · 3"));
    expect(headings()).toContain("Reviewing · 1 · 3 queued");

    // Parked's reviews are parked, so its menu unparks them; its link removes them all, after asking, with Undo.
    expect(await sectionMenu("Parked")).toEqual(["Unpark all 120", "Rerun all 120"]);
    await closeMenu();
    click(await enabled(() => link("parked")!));
    const remove = await screen.findByRole("alertdialog", { name: "Remove 120 reviews from the list?" });
    expect(remove).toHaveTextContent("They move to Past reviews, where Restore puts them back");
    click(within(remove).getByRole("button", { name: "Remove 120 reviews" }));
    await said(/^Removed 120 reviews from the list\.$/);
    // Prompting Time passes at most 64 arguments to one call, so the 120 go in calls of 32, 32, 32, and 24.
    expect(host.calls("remove").slice(1).map((args) => args.length)).toEqual([64, 64, 64, 48]);
    expect(new Set(host.calls("remove").slice(1).flat()).size).toBe(121);
    await waitFor(() => expect(headings()).not.toContain("Parked · 120"));
    // The review selected before stays selected through every section's action.
    expect(bar()).toHaveTextContent("1 selected in Needs a look");

    click(await enabled(() => within(getStatus().parentElement!).getByRole("button", { name: "Undo" })));
    await waitFor(() => expect(headings()).toContain("Parked · 120"));
    // With --undo after each call's runs, 31 fit in a call.
    const undos = host.calls("remove").slice(5);
    expect(undos.map((args) => args.length)).toEqual([63, 63, 63, 55]);
    expect(undos.every((args) => args.at(-1) === "--undo")).toBe(true);
  });

  it("says in a link's question which reviews it leaves alone, keeps Undo for a park from a link, and runs a link on one review at once", async () => {
    // wooper-status offers no Rerun for a run whose run.json it can't read.
    const unreadable = review(10, morning(10), { outcome: "failed", verdict: null }, { group: "failed", dot: "error", actions: ["park", "remove"] });
    const host = renderWithFakeHost({ openOnReady: "/", status: statusOf(unreadable, failed(11), failed(12), ...many(queued, 20, 3), parked(30)) });
    await list("Review failed");
    expect(link("failed")).toHaveTextContent(/^Rerun 2 of 3$/);
    click(link("failed")!);
    const rerun = await screen.findByRole("alertdialog", { name: "Rerun 2 reviews?" });
    expect(rerun).toHaveTextContent("1 other review stays, since Rerun doesn't apply to it.");
    click(within(rerun).getByRole("button", { name: "Rerun 2 reviews" }));
    await said("Queued 2 reruns; they start as slots free. Left “Change number 10” alone: Rerun doesn't apply.");
    expect(host.calls("rerun")).toEqual([["--item", expect.stringMatching(/Z-12$/), "--item", expect.stringMatching(/Z-11$/)]]);

    // The two reruns wait in Reviewing beside the three reviews that wait for the next round.
    await waitFor(() => expect(headings()).toEqual(["Review failed · 1", "Reviewing · 5 queued", "Parked · 1"]));
    click(await enabled(() => link("reviewing")!));
    const skip = await screen.findByRole("alertdialog", { name: "Park 5 reviews?" });
    expect(skip).toHaveTextContent("They move to Parked with nothing posted to GitHub, a review that still runs stops");
    click(within(skip).getByRole("button", { name: "Park 5 reviews" }));
    await said(/^Parked 5 reviews\.$/);
    await waitFor(() => expect(headings()).toEqual(["Review failed · 1", "Parked · 6"]));
    click(await enabled(() => within(getStatus().parentElement!).getByRole("button", { name: "Undo" })));
    await waitFor(() => expect(headings()).toEqual(["Review failed · 1", "Reviewing · 5 queued", "Parked · 1"]));
    const queuedRuns = ["--item", expect.stringMatching(/Z-12$/), "--item", expect.stringMatching(/Z-11$/), "--item", expect.stringMatching(/Z-22$/), "--item", expect.stringMatching(/Z-21$/), "--item", expect.stringMatching(/Z-20$/)];
    expect(host.calls("park")).toEqual([queuedRuns, [...queuedRuns, "--undo"]]);

    // A link on one review says its plain label, and runs without asking.
    expect(link("parked")).toHaveTextContent(/^Remove$/);
    click(await enabled(() => link("parked")!));
    await said(/^Removed “Change number 30” from the list\.$/);
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
    expect(host.calls("remove")).toEqual([[expect.stringMatching(/Z-30$/)]]);
  });

  it("selects reviews across sections, and runs each action the bar offers on the ones it fits with one call, keeping the rest and the failed ones selected", async () => {
    const host = renderWithFakeHost({
      openOnReady: "/",
      status: statusOf(ready(1), ready(2), look(3), look(4), running(90)),
      refuse: (action, [run]) => (action === "rerun" && run.endsWith("Z-3") ? "wooper-rerun: gh can't reach GitHub" : null),
    });
    await list("Ready to approve");
    press("j");
    press("x");
    for (const title of ["Change number 3", "Change number 4", "Change number 90"]) click(rowBox(title));
    expect(bar()).toHaveTextContent("4 selected in 3 sections");
    expect(barButtons()).toEqual(["Park all 4", "Rerun 3 of 4", "Remove 3 of 4", "Clear"]);

    click(await enabled(() => within(bar()!).getByRole("button", { name: "Rerun 3 of 4" })));
    await said("Queued 2 reruns; they start as slots free. Left “Change number 90” alone: still running.");
    expect(screen.getByRole("alert")).toHaveTextContent("“Change number 3”: wooper-rerun: gh can't reach GitHub");
    expect(host.calls("rerun")).toEqual([["--item", expect.stringMatching(/Z-2$/), "--item", expect.stringMatching(/Z-4$/), "--item", expect.stringMatching(/Z-3$/)]]);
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
    expect(barButtons()).toEqual(["Park all 3", "Rerun 2 of 3", "Remove 2 of 3", "Clear"]);
    click(await enabled(() => within(bar()!).getByRole("button", { name: "Remove 2 of 3" })));
    const ask = await screen.findByRole("alertdialog", { name: "Remove 2 reviews from the list?" });
    expect(ask).toHaveTextContent("1 other review stays, since Remove doesn't apply to it.");
    click(within(ask).getByRole("button", { name: "Remove 2 reviews" }));
    await said("Removed 2 reviews from the list. Left “Change number 90” alone: still running.");
    // The reruns of 2 and 4 wait in Reviewing beside 90.
    await waitFor(() => expect(headings()).toEqual(["Reviewing · 1 · 2 queued"]));
    expect(bar()).toHaveTextContent("1 selected in Reviewing");
  });

  it("selects one review from its ⋯ menu, and parks one without asking first", async () => {
    const host = renderWithFakeHost({ openOnReady: "/", status: statusOf(...today(3)) });
    await list("Needs a look");
    click(screen.getByRole("button", { name: "Actions for Change number 2" }));
    const select = await screen.findByRole("menuitem", { name: "Select" });
    await waitFor(() => expect(screen.getByRole("menu")).toBeVisible());
    click(select);
    await waitFor(() => expect(bar()).toHaveTextContent("1 selected in Needs a look"));
    click(await enabled(() => within(bar()!).getByRole("button", { name: "Park" })));
    await said("Parked “Change number 2”.");
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
    expect(host.calls("park")).toEqual([[expect.stringMatching(/Z-2$/)]]);
  });

  it("moves with j and k across the sections, past a folded one, toggles with x, selects all shown with ⌘A, clears with Escape, and opens with Enter", async () => {
    const host = renderWithFakeHost({ openOnReady: "/", status: statusOf(ready(1), ready(2), look(3), look(4), ...many(parked, 10, 60)) });
    await list("Ready to approve");
    const selected = () => document.querySelector("[data-selected] .w-row-title")?.textContent;
    click(screen.getByRole("button", { name: "Needs a look · 2" }));
    press("j");
    press("j");
    expect(selected()).toBe("Change number 1");
    // The next row is Parked's first, past folded Needs a look.
    press("j");
    expect(selected()).toBe("Change number 69");
    press("k");
    expect(selected()).toBe("Change number 1");
    press("x");
    expect(bar()).toHaveTextContent("1 selected in Ready to approve");
    press("x");
    expect(bar()).toBeNull();
    // A row's checkbox takes no text, so the list's keys work while it has the focus.
    rowBox("Change number 1").focus();
    press("x");
    expect(bar()).toHaveTextContent("1 selected in Ready to approve");
    press("x");
    expect(bar()).toBeNull();
    // k from the first row goes around to Parked's 10th, the last row shown.
    press("k");
    press("k");
    expect(selected()).toBe("Change number 60");

    // ⌘A selects every row shown: not the folded section's, nor Parked's past its first 10.
    press("a", { metaKey: true });
    expect(bar()).toHaveTextContent("12 selected in 2 sections");
    press("Escape");
    expect(bar()).toBeNull();

    (document.activeElement as HTMLElement).blur();
    press("Enter");
    await waitFor(() => expect(host.reviewCalls()).toEqual([[expect.stringMatching(/Z-60$/)]]));
  });

  it("keeps what an action did, its Undo, and why any of it failed in view with the list's line, wherever the list scrolled to", async () => {
    const removeCss = usePageCss();
    try {
      renderWithFakeHost({
        openOnReady: "/",
        status: statusOf(...many(look, 1, 2), ...many(failed, 10, 3), ...many(parked, 200, 60)),
        refuse: (action, [run]) => (action === "park" && run.endsWith("Z-11") ? "wooper-park: no run directory names this run" : null),
      });
      await list("Review failed");
      click(screen.getByRole("checkbox", { name: "Select all 3 in Review failed" }));
      click(await enabled(() => within(bar()!).getByRole("button", { name: "Park all 3" })));
      await said(/^Parked 2 reviews\.$/);
      expect(screen.getByRole("alert")).toHaveTextContent("“Change number 11”: wooper-park: no run directory names this run");
      // One block sticks at the top of the tab's body: the line, which now holds the review that failed,
      // the notice with its Undo, and why it failed. The rows scroll under it.
      const stuck = stuckIn(getStatus());
      expect(stuckIn(bar()!)).toBe(stuck);
      expect(stuckIn(screen.getByRole("alert"))).toBe(stuck);
      expect(stuck).toContainElement(within(getStatus().parentElement!).getByRole("button", { name: "Undo" }));
      expect(stuck).not.toContainElement(document.querySelector<HTMLElement>(".w-sections"));
    } finally {
      removeCss();
    }
  });
});

describe("each row's pull request size", () => {
  beforeEach(() => vi.useFakeTimers({ now: NOW, toFake: ["Date"] }));
  afterEach(() => vi.useRealTimers());

  it("says the lines a review's PR adds and removes and the files it changes after the row's line, and nothing when Wooper gave no size", async () => {
    const sized = review(1, morning(1), { additions: 78, deletions: 1, changed_files: 2 });
    const one = review(2, morning(2), { additions: 3, deletions: 0, changed_files: 1 });
    const older = review(3, at(24, 10), { additions: 5, deletions: 4, changed_files: 3 });
    const unsized = review(4, morning(4));
    const removed = review(5, morning(5), { additions: 12, deletions: 7, changed_files: 4, removed_by_user: true, needs_you: false });
    renderWithFakeHost({ openOnReady: "/", status: statusOf(sized, one, older, unsized, [removed[0], null]) });
    await list("Needs a look");
    click(within(line() as HTMLElement).getByRole("button", { name: "Show them" }));
    const detail = (pr: number) => document.querySelector(`[data-row$="Z-${pr}"] .w-row-detail`)!.textContent;
    expect(detail(1)).toBe("widgets#1 · @alex · 1 finding · +78 −1 · 2 files");
    expect(detail(2)).toBe("widgets#2 · @alex · 1 finding · +3 −0 · 1 file");
    // The day an older review started comes after its size.
    expect(detail(3)).toBe("widgets#3 · @alex · 1 finding · +5 −4 · 3 files · Jul 24");
    expect(detail(4)).toBe("widgets#4 · @alex · 1 finding");
    // Each part of the row's line is one plain span, in the line's color, so a part that doesn't fit
    // drops out whole: the size and the file count are two.
    const parts = [...document.querySelector('[data-row$="Z-1"] .w-row-detail')!.children];
    expect(parts.map((part) => part.textContent)).toEqual(["widgets#1", " · @alex", " · 1 finding", " · +78 −1", " · 2 files"]);
    expect(parts.every((part) => part.tagName === "SPAN" && part.className === "")).toBe(true);

    click(tab("Past reviews"));
    await list("Removed");
    expect(detail(5)).toMatch(/^widgets#5 · @alex · [^·]+ · \+12 −7 · 4 files$/);
  });
});

// Status sections once ran together; each title is now a size above the rows, with the theme's
// divider above every section but the first. jsdom resolves no theme variables, so this checks the rules.
describe("the list's section titles", () => {
  beforeEach(() => vi.useFakeTimers({ now: NOW, toFake: ["Date"] }));
  afterEach(() => vi.useRealTimers());

  it("are one size above the rows and semibold, with the theme's divider above all but the first", async () => {
    const removeCss = usePageCss();
    try {
      renderWithFakeHost({ openOnReady: "/", status: statusOf(...many(look, 1, 2), ...many(failed, 10, 1)) });
      await list("Review failed");
      for (const id of ["look", "failed"]) {
        const title = getComputedStyle(section(id).querySelector(".w-section-title")!);
        expect(title.fontSize, id).toBe("var(--s-size-lg)");
        expect(title.fontWeight, id).toBe("var(--s-weight-semibold)");
      }
      expect(getComputedStyle(section("look")).getPropertyValue("border-block-start")).toBe("");
      expect(getComputedStyle(section("failed")).getPropertyValue("border-block-start")).toBe("var(--s-divider-width) var(--s-divider-style) var(--s-divider-color)");
      expect(getComputedStyle(section("failed")).getPropertyValue("padding-block-start")).toBe("var(--s-space-16)");
    } finally {
      removeCss();
    }
  });
});
