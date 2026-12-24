import { fireEvent as dom, screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { matches } from "./Reviews";
import { status } from "./fixtures";
import { HOLD_MS } from "./store";
import { renderWithFakeHost } from "./test/connect";
import { usePageCss } from "./test/layout";

/** Waits for the line under the list or header to say what an action did, past its pending words. */
const said = (text: string | RegExp) => waitFor(() => expect(screen.getByRole("status")).toHaveTextContent(text));

// Solid applies updates in a microtask, so each event is followed by flush() to see its effect.
const fireEvent = {
  click: (element: Element) => (dom.click(element), flush()),
  input: (element: Element, init: object) => (dom.input(element, init), flush()),
};
/** A key pressed where the focus is, or on the page when nothing has it. */
const press = (key: string, init: object = {}) => (dom.keyDown(document.activeElement ?? document.body, { key, ...init }), flush());

const RUN = "20310727T010246Z-101";
const EARLIER = "20310726T120000Z-107";
const TITLE = "refactor(cache): separate the cache configuration";
const CACHE = /^(?!Actions for ).*refactor\(cache\)/;

const tab = (name: string) => within(screen.getByRole("navigation", { name: "Whooper" })).getByRole("button", { name: new RegExp(`^${name}`) });
const rail = () => screen.getByRole("button", { name: /^Whooper/, expanded: false });
/** A section's list of rows, by the section's name, once it shows. */
const list = (name: string) => screen.findByRole("list", { name });
/** The sections of the tab shown, once they show. */
const sections = () =>
  waitFor(() => {
    const found = document.querySelector<HTMLElement>(".w-sections");
    expect(found).not.toBeNull();
    return found!;
  });
/** The names and counts of the sections shown, in order. */
const headings = () => [...document.querySelectorAll(".w-section-title")].map((heading) => heading.textContent);
const titlesIn = (element: ParentNode) => [...element.querySelectorAll(".w-row-title")].map((title) => title.textContent);
/** The titles of the rows shown, section after section. */
const rowTitles = () => titlesIn(document);
const search = (name = "Search reviews") => screen.getByRole("searchbox", { name });
/** Opens a row's ⋯ menu and chooses item. */
async function choose(title: string, item: string) {
  fireEvent.click(screen.getByRole("button", { name: `Actions for ${title}` }));
  const choice = await screen.findByRole("menuitem", { name: item });
  await waitFor(() => expect(choice).not.toHaveAttribute("data-disabled"), { timeout: 2_000 });
  fireEvent.click(choice);
}

describe("the page's tabs", () => {
  it("opens on Reviews at /: Whooper's status, the tabs with their counts, and the reviews that wait on you first", async () => {
    const host = renderWithFakeHost({ openOnReady: "/" });
    expect(await screen.findByRole("heading", { name: "Reviews" })).toBeInTheDocument();
    const ready = await list("Ready to approve");
    const nav = screen.getByRole("navigation", { name: "Whooper" });
    expect(within(nav).getByText("Can't review · Docker isn't running")).toBeInTheDocument();
    // The tab counts the reviews waiting on you; the header also says how many the list holds.
    expect(tab("Reviews")).toHaveTextContent("Reviews5");
    expect(tab("Reviews")).toHaveAttribute("aria-current", "page");
    expect(tab("Causes")).toHaveTextContent("Causes1");
    expect(tab("Past reviews")).not.toHaveAttribute("aria-current");
    expect(screen.getByText("5 waiting on you")).toBeInTheDocument();
    expect(screen.getByText("7 reviews from today")).toBeInTheDocument();
    // One section per group, those that wait on you first; a group with no review has none.
    expect(headings()).toEqual(["Ready to approve · 3", "Needs a look · 1", "Review failed · 1", "Reviewing · 1", "Waiting · 1"]);
    expect(within(ready).getByRole("button", { name: CACHE })).toHaveTextContent("widgets#101 · @alex · 2 findings");
    // Prompting Time lists the reviews, so the page reads only the status and today's reviews.
    expect(host.calls("status")).toEqual([[]]);
    expect(host.calls("reviews")).toEqual([["--since", expect.any(String)]]);
    expect(host.calls("show-review")).toEqual([]);
  });

  it("lists one row per pull request, its newest review: earlier failed attempts are no rows, change no count, and open from the version menu", async () => {
    const base = status().reviews;
    const attempt = (run: string, minutes: number) => {
      const newest = base.find((review) => review.run_id === run)!;
      const at = new Date(Date.parse(newest.started_at) - minutes * 60_000);
      const id = `${at.toISOString().replace(/[-:]|\.\d+/g, "")}-${newest.pr}`;
      return { ...newest, run_id: id, started_at: at.toISOString(), ended_at: at.toISOString(), outcome: "failed" as const, verdict: null,
        findings: 0, safe_to_approve: false, needs_you: false, cause: { id: "unknown", summary: "The review stopped unexpectedly", scope: "pr" as const } };
    };
    // #101 failed twice before its newest review, which is ready; #109 failed before its newest failed too.
    const reviews = base.flatMap((review) =>
      review.run_id === RUN ? [review, attempt(RUN, 20), attempt(RUN, 40)] : review.run_id === "20310727T005510Z-109" ? [review, attempt(review.run_id, 30)] : [review],
    );
    const host = renderWithFakeHost({ openOnReady: "/", status: { reviews } });
    const failed = await list("Review failed");
    expect(screen.getByText("5 waiting on you")).toBeInTheDocument();
    expect(screen.getByText("7 reviews from today")).toBeInTheDocument();
    expect(headings()).toEqual(["Ready to approve · 3", "Needs a look · 1", "Review failed · 1", "Reviewing · 1", "Waiting · 1"]);
    expect(titlesIn(failed)).toEqual(["keep only shared types in domain"]);
    expect(screen.getByRole("checkbox", { name: "Select the review in Review failed" })).toBeInTheDocument();
    press("a", { metaKey: true });
    expect(screen.getByRole("region", { name: "Selected reviews" })).toHaveTextContent("7 selected in 5 sections");
    press("Escape");
    fireEvent.click(tab("Past reviews"));
    expect(await screen.findByText("No past reviews from today")).toBeInTheDocument();

    host.open(`/reviews/${RUN}`);
    const versions = await screen.findByRole("combobox", { name: "Versions of this review" });
    await waitFor(() => expect(within(versions).getAllByRole("option")).toHaveLength(3));
  });

  it("opens each tab at its route, and marks the tab whose list holds the review or cause Prompting Time opens", async () => {
    const host = renderWithFakeHost({ openOnReady: "/" });
    await list("Ready to approve");
    fireEvent.click(tab("Past reviews"));
    expect(await screen.findByRole("heading", { name: "Past reviews" })).toBeInTheDocument();
    // The first review of #107, which a newer review replaced, is no row: its version menu opens it.
    expect(await screen.findByText("No past reviews from today")).toBeInTheDocument();
    expect(headings()).toEqual([]);

    fireEvent.click(tab("Causes"));
    expect(await screen.findByRole("heading", { name: "Docker isn't running" })).toBeInTheDocument();
    expect(screen.getByText(/^Stops every review · since .* · 1 review waiting$/)).toBeInTheDocument();
    expect(tab("Causes")).toHaveAttribute("aria-current", "page");

    host.open(`/reviews/${RUN}`);
    fireEvent.click(await screen.findByRole("button", { name: "Back to the list" }));
    expect(await screen.findByRole("heading", { name: "Reviews" })).toBeInTheDocument();

    // An earlier review belongs to the list of its PR's newest.
    host.open(`/reviews/${EARLIER}`);
    await screen.findByText(/Review 1 of 2, read-only/, undefined, { timeout: 15_000 });
    fireEvent.click(rail());
    expect(tab("Reviews")).toHaveAttribute("aria-current", "page");
    fireEvent.click(screen.getByRole("button", { name: "Back to the list" }));
    expect(await screen.findByRole("heading", { name: "Reviews" })).toBeInTheDocument();

    host.open("/causes/docker_unavailable");
    expect(await screen.findByRole("heading", { name: "Causes" })).toBeInTheDocument();
    expect(tab("Causes")).toHaveAttribute("aria-current", "page");
    fireEvent.click(within(screen.getByRole("list", { name: "Reviews it holds back" })).getByRole("button", { name: /widgets#115/ }));
    expect(await screen.findByRole("heading", { name: "Waiting · Docker isn't running" })).toBeInTheDocument();
  }, 30_000);

  it("searches by title, repo, PR number, or author, with section counts that follow the search, and keeps the search and folds for Back", async () => {
    const host = renderWithFakeHost({ openOnReady: "/" });
    await list("Ready to approve");
    fireEvent.input(search(), { target: { value: "gadgets" } });
    expect(headings()).toEqual(["Review failed · 1"]);
    fireEvent.input(search(), { target: { value: "#133" } });
    expect(rowTitles()).toEqual(["feat(projects): check names before they name a bucket"]);
    fireEvent.input(search(), { target: { value: "@ALEX" } });
    expect(rowTitles()).toEqual([TITLE]);
    fireEvent.input(search(), { target: { value: "widgets upload" } });
    expect(rowTitles()).toEqual(["feat(upload): retry uploads with a policy"]);
    fireEvent.input(search(), { target: { value: "nothing like this" } });
    expect(screen.getByText("No reviews match.")).toBeInTheDocument();

    fireEvent.input(search(), { target: { value: "widgets" } });
    // A section with nothing that matches isn't shown.
    expect(headings()).toEqual(["Ready to approve · 3", "Needs a look · 1", "Reviewing · 1", "Waiting · 1"]);
    // A click on a section's header folds it to that line, which keeps its count.
    fireEvent.click(screen.getByRole("button", { name: "Needs a look · 1" }));
    expect(screen.getByRole("button", { name: "Needs a look · 1" })).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByRole("list", { name: "Needs a look" })).not.toBeInTheDocument();

    // The search and the folds wait while a review shows, for Back to the list.
    fireEvent.click(within(await list("Ready to approve")).getByRole("button", { name: CACHE }));
    fireEvent.click(await screen.findByRole("button", { name: "Back to the list" }));
    expect(await screen.findByRole("searchbox", { name: "Search reviews" })).toHaveValue("widgets");
    expect(screen.getByRole("button", { name: "Needs a look · 1" })).toHaveAttribute("aria-expanded", "false");
    fireEvent.click(screen.getByRole("button", { name: "Needs a look · 1" }));
    expect(titlesIn(await list("Needs a look"))).toEqual(["fix(store): make writers honor version constraints"]);
    expect(host.calls("show-review")).toEqual([[RUN]]);
  });

  it("reruns a removed review from Past reviews, which puts it back in the list", async () => {
    const host = renderWithFakeHost({ openOnReady: "/" });
    await list("Ready to approve");
    await choose(TITLE, "Remove");
    await said("Removed “refactor(cache): separate the cache configuration” from the list.");
    fireEvent.click(tab("Past reviews"));
    const removed = await list("Removed");
    fireEvent.click(within(removed).getByRole("button", { name: `Actions for ${TITLE}` }));
    expect((await screen.findAllByRole("menuitem")).map((item) => item.textContent)).toEqual(["Open", "Select", "Restore to the list", "Rerun"]);
    const rerun = screen.getByRole("menuitem", { name: "Rerun" });
    await waitFor(() => expect(rerun).not.toHaveAttribute("data-disabled"), { timeout: 2_000 });
    fireEvent.click(rerun);
    await waitFor(() => expect(host.calls("rerun")).toEqual([[RUN]]));
    await waitFor(() => expect(within(removed).queryByRole("button", { name: CACHE })).not.toBeInTheDocument());
  });

  it("parks a review from its row with Undo, removes it to Past reviews, which restores it, and reruns it", async () => {
    const host = renderWithFakeHost({ openOnReady: "/" });
    await list("Ready to approve");
    fireEvent.click(screen.getByRole("button", { name: `Actions for ${TITLE}` }));
    expect((await screen.findAllByRole("menuitem")).map((item) => item.textContent)).toEqual(["Open", "Select", "Park", "Rerun", "Remove"]);
    fireEvent.click(screen.getByRole("menuitem", { name: "Park" }));
    await said("Parked “refactor(cache): separate the cache configuration”.");
    // A parked review moves to Parked.
    await waitFor(() => expect(within(screen.getByRole("list", { name: "Parked" })).getByRole("button", { name: CACHE })).toBeInTheDocument());
    await waitFor(() => expect(within(screen.getByRole("status").parentElement!).getByRole("button", { name: "Undo" })).toBeEnabled(), { timeout: 2_000 });
    fireEvent.click(within(screen.getByRole("status").parentElement!).getByRole("button", { name: "Undo" }));
    await waitFor(() => expect(within(screen.getByRole("list", { name: "Ready to approve" })).getByRole("button", { name: CACHE })).toBeInTheDocument());
    expect(host.calls("park")).toEqual([[RUN], [RUN, "--undo"]]);

    await choose(TITLE, "Remove");
    await said("Removed “refactor(cache): separate the cache configuration” from the list.");
    await waitFor(() => expect(screen.queryByRole("button", { name: CACHE })).not.toBeInTheDocument());
    expect(tab("Reviews")).toHaveTextContent("Reviews4");
    fireEvent.click(tab("Past reviews"));
    const past = await list("Removed");
    expect(within(past).getByRole("button", { name: CACHE })).toBeInTheDocument();
    await choose(TITLE, "Restore to the list");
    await said("Restored “refactor(cache): separate the cache configuration” to the list.");
    await waitFor(() => expect(within(past).queryByRole("button", { name: CACHE })).not.toBeInTheDocument());
    expect(host.calls("remove")).toEqual([[RUN], [RUN, "--undo"]]);

    fireEvent.click(tab("Reviews"));
    await list("Ready to approve");
    await choose(TITLE, "Rerun");
    await said("Queued a rerun of “refactor(cache): separate the cache configuration”; it starts as a slot frees.");
    expect(host.calls("rerun")).toEqual([[RUN]]);

    await choose(TITLE, "Open");
    expect(await screen.findByRole("button", { name: "Back to the list" })).toBeInTheDocument();
    expect(host.calls("show-review")).toEqual([[RUN]]);
  }, 30_000);

  it("offers only the row actions whooper-status lists for the review, such as Park alone while it runs", async () => {
    renderWithFakeHost({ openOnReady: "/" });
    await list("Reviewing");
    fireEvent.click(screen.getByRole("button", { name: /^Actions for feat\(api\)/ }));
    expect((await screen.findAllByRole("menuitem")).map((item) => item.textContent)).toEqual(["Open", "Select", "Park"]);
  });

  it("pauses and resumes Whooper, and polls now, from any tab's header", async () => {
    const host = renderWithFakeHost({ openOnReady: "/causes" });
    expect(await screen.findByRole("heading", { name: "Causes" })).toBeInTheDocument();
    await waitFor(() => expect(screen.getByRole("button", { name: "Pause" })).toBeEnabled());
    fireEvent.click(screen.getByRole("button", { name: "Pause" }));
    // A cause that stops every review outranks the pause in whooper-status's words, so the page adds it.
    expect(await screen.findByText("Paused · Can't review · Docker isn't running")).toBeInTheDocument();
    await waitFor(() => expect(screen.getByRole("button", { name: "Resume" })).toBeEnabled(), { timeout: 2_000 });
    fireEvent.click(screen.getByRole("button", { name: "Resume" }));
    expect(await screen.findByRole("button", { name: "Pause" })).toBeInTheDocument();
    expect(host.calls("pause")).toEqual([[]]);
    expect(host.calls("resume")).toEqual([[]]);

    fireEvent.click(tab("Reviews"));
    await list("Ready to approve");
    await waitFor(() => expect(screen.getByRole("button", { name: "Pause" })).toBeEnabled(), { timeout: 2_000 });
    fireEvent.click(screen.getByRole("button", { name: "Check now" }));
    expect(screen.getByRole("button", { name: "Checking GitHub…" })).toBeDisabled();
    // A round, which can take minutes, holds only Check now.
    expect(screen.getByRole("button", { name: "Pause" })).toBeEnabled();
    expect(await screen.findByRole("button", { name: "Check now" })).toBeEnabled();
    expect(host.calls("check")).toEqual([[]]);
  });

  it("selects rows with j and k, around the ends, and opens the selected one with Enter, also after Back to the list", async () => {
    const host = renderWithFakeHost({ openOnReady: "/" });
    await list("Ready to approve");
    const selected = () => document.querySelector("[data-selected] .w-row-title")?.textContent;
    const titles = rowTitles();
    press("j");
    expect(selected()).toBe(titles[0]);
    expect(document.activeElement).toHaveClass("w-row-open");
    press("j");
    expect(selected()).toBe(titles[1]);
    press("k");
    press("k");
    expect(selected()).toBe(titles.at(-1));
    // Not while typing in the search.
    search().focus();
    press("j");
    expect(selected()).toBe(titles.at(-1));

    fireEvent.input(search(), { target: { value: "cache" } });
    (document.activeElement as HTMLElement).blur();
    press("j");
    expect(selected()).toMatch(/refactor\(cache\)/);
    // The focused row's button takes Enter as a click.
    dom.click(document.activeElement!);
    flush();
    fireEvent.click(await screen.findByRole("button", { name: "Back to the list" }));
    await list("Ready to approve");
    expect(selected()).toMatch(/refactor\(cache\)/);
    expect(document.activeElement).toBe(document.body);
    press("Enter");
    expect(await screen.findByRole("button", { name: "Back to the list" })).toBeInTheDocument();
    // The second open reads the review again once the first open's read ends.
    await waitFor(() => expect(host.calls("show-review")).toEqual([[RUN], [RUN]]));
  });

  it("moves through Past reviews with j and k, and leaves the list alone while a row's menu is open, which Escape closes from anywhere", async () => {
    const removed = status().reviews.map((review) => (review.run_id === "20310727T014000Z-120" ? { ...review, removed_by_user: true } : review));
    renderWithFakeHost({ openOnReady: "/", status: { reviews: removed } });
    await list("Ready to approve");
    fireEvent.click(screen.getByRole("button", { name: `Actions for ${TITLE}` }));
    const menu = await screen.findByRole("menu");
    await waitFor(() => expect(menu).toBeVisible());
    press("j");
    expect(document.querySelector("[data-selected]")).toBeNull();
    // Also when the focus left the menu.
    (document.activeElement as HTMLElement).blur();
    press("Escape");
    await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());

    fireEvent.click(tab("Past reviews"));
    const past = await list("Removed");
    press("k");
    expect(past.querySelector("[data-selected]")).toHaveTextContent("feat(api): page the orders list");
  });

  it("folds the tabs to a rail while a review shows, which unfolds them with the review open, « folds again, and Back unfolds", async () => {
    renderWithFakeHost({ openOnReady: `/reviews/${RUN}` });
    expect(await screen.findByRole("button", { name: "Back to the list" })).toBeInTheDocument();
    await waitFor(() => expect(rail()).toHaveAccessibleName("Whooper · 5 waiting on you"));
    expect(screen.queryByRole("navigation", { name: "Whooper" })).not.toBeInTheDocument();
    fireEvent.click(rail());
    expect(tab("Reviews")).toHaveAttribute("aria-current", "page");
    expect(screen.getByRole("button", { name: "Back to the list" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Fold the tabs" }));
    expect(screen.queryByRole("navigation", { name: "Whooper" })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Back to the list" }));
    expect(await screen.findByRole("heading", { name: "Reviews" })).toBeInTheDocument();
    expect(tab("Reviews")).toBeInTheDocument();
    // The lists have nothing to fold to.
    expect(screen.queryByRole("button", { name: "Fold the tabs" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /^Whooper/, expanded: false })).not.toBeInTheDocument();
  });

  it("names only Whooper on the rail when nothing waits on you, and opens each review folded", async () => {
    const host = renderWithFakeHost({ openOnReady: `/reviews/${RUN}` });
    await screen.findByRole("button", { name: "Back to the list" });
    await waitFor(() => expect(rail()).toHaveAccessibleName("Whooper · 5 waiting on you"));
    fireEvent.click(rail());
    host.open(`/reviews/${EARLIER}`);
    await screen.findByText(/Review 1 of 2, read-only/, undefined, { timeout: 15_000 });
    expect(rail()).toBeInTheDocument();
    // Park each review that waits on you, from a list.
    host.open("/");
    for (const title of await waitFor(() => {
      const waiting = ["Ready to approve", "Needs a look", "Review failed"].flatMap((name) => titlesIn(screen.getByRole("list", { name })));
      expect(waiting).toHaveLength(5);
      return waiting as string[];
    }))
    {
      await choose(title, "Park");
      // Each park holds the row actions for HOLD_MS after its reply.
      await screen.findByText(`Parked “${title}”.`);
      await new Promise((resolve) => setTimeout(resolve, HOLD_MS + 50));
    }
    await waitFor(() => expect(tab("Reviews")).toHaveTextContent(/^Reviews$/));
    host.open(`/reviews/${RUN}`);
    await waitFor(() => expect(rail()).toHaveAccessibleName("Whooper"));
  }, 30_000);

  it("finds a review only when every word of the search is in its text", () => {
    expect(matches("", "anything")).toBe(true);
    expect(matches("Widgets  #101", "refactor example-org/widgets #101 @alex")).toBe(true);
    expect(matches("widgets #102", "refactor example-org/widgets #101 @alex")).toBe(false);
  });
});

describe("selecting rows to act on several reviews at once", () => {
  const shown = (box: HTMLElement) => getComputedStyle(box).visibility !== "hidden";
  const boxes = (element: HTMLElement) => [...element.querySelectorAll<HTMLInputElement>(".w-row-check")];
  const bar = () => screen.queryByRole("region", { name: "Selected reviews" });
  const barButtons = () => within(bar()!).getAllByRole("button").map((button) => button.textContent);
  /** The run IDs of the rows whose checkbox is checked. */
  const checkedRuns = (element: HTMLElement) => boxes(element).filter((box) => box.checked).map((box) => box.closest("[data-row]")!.getAttribute("data-row"));
  const runs = (element: ParentNode) => [...element.querySelectorAll("[data-row]")].map((row) => row.getAttribute("data-row")!);
  /** The run IDs of the rows a section shows, or none while it isn't shown. */
  const runsIn = (name: string) => {
    const found = screen.queryByRole("list", { name });
    return found ? runs(found) : [];
  };
  const titleOf = (run: string) => document.querySelector(`[data-row="${run}"] .w-row-title`)!.textContent!;
  const shiftClick = (element: Element) => (dom.click(element, { shiftKey: true }), flush());
  const barButton = (name: string) => enabledIn(() => within(bar()!).getByRole("button", { name }));
  const enabledIn = (find: () => HTMLElement) =>
    waitFor(
      () => {
        expect(find()).toBeEnabled();
        return find();
      },
      { timeout: 2_000 },
    );

  it("shows a checkbox on every row an action fits, which a click checks without opening the review; x, Shift-click within a section, ⌘A, and Escape", async () => {
    const removeCss = usePageCss();
    try {
      const host = renderWithFakeHost({ openOnReady: "/" });
      const reviews = await sections();
      const box = (i: number) => boxes(reviews)[i];
      // Every row's checkbox shows from the start, before any row is selected or checked.
      expect(boxes(reviews)).toHaveLength(7);
      expect(boxes(reviews).every((b) => shown(b))).toBe(true);
      expect(document.querySelector("[data-selected]")).toBeNull();

      // A click checks the row and selects it, and opens nothing; another unchecks it.
      fireEvent.click(box(1));
      expect(box(1)).toBeChecked();
      expect(bar()).toHaveTextContent("1 selected in Ready to approve");
      expect(document.querySelector("[data-selected]")).toContainElement(box(1));
      expect(screen.getByRole("heading", { name: "Reviews" })).toBeInTheDocument();
      fireEvent.click(box(1));
      expect(bar()).toBeNull();
      await new Promise((resolve) => setTimeout(resolve, 0));
      expect(host.calls("show-review")).toEqual([]);

      press("k");
      press("x");
      expect(box(0)).toBeChecked();
      expect(boxes(reviews).every((b) => shown(b))).toBe(true);
      expect(bar()).toHaveTextContent("1 selected in Ready to approve");
      expect(barButtons()).toEqual(["Park", "Rerun", "Remove", "Clear"]);

      // Shift and a click checks every row of its section from the last one checked to it, and unchecks the same way.
      shiftClick(box(2));
      expect(checkedRuns(reviews)).toEqual(runs(reviews).slice(0, 3));
      expect(bar()).toHaveTextContent("3 selected in Ready to approve");
      shiftClick(box(1));
      expect(checkedRuns(reviews)).toEqual(runs(reviews).slice(0, 1));
      // In another section it checks only the row clicked.
      shiftClick(box(3));
      expect(box(3).closest("ul")).toHaveAttribute("aria-label", "Needs a look");
      expect(checkedRuns(reviews)).toEqual([runs(reviews)[0], runs(reviews)[3]]);
      expect(bar()).toHaveTextContent("2 selected in 2 sections");
      fireEvent.click(box(3));

      // A running review offers only Park; the bar offers each action that fits any checked row, with how many it fits.
      fireEvent.click(box(5));
      expect(box(5).closest("ul")).toHaveAttribute("aria-label", "Reviewing");
      expect(barButtons()).toEqual(["Park all 2", "Rerun 1 of 2", "Remove 1 of 2", "Clear"]);
      fireEvent.click(box(0));
      expect(barButtons()).toEqual(["Park", "Clear"]);
      // A click selects the row it checks or unchecks, and x then checks it again.
      fireEvent.click(box(5));
      expect(bar()).toBeNull();
      press("x");
      expect(box(5)).toBeChecked();
      expect(bar()).toHaveTextContent("1 selected in Reviewing");

      press("Escape");
      expect(bar()).toBeNull();
      expect(checkedRuns(reviews)).toEqual([]);
      expect(boxes(reviews).every((b) => shown(b))).toBe(true);

      // ⌘A selects every row the search shows, but not while typing in it, where it selects the text.
      fireEvent.input(search(), { target: { value: "widgets" } });
      search().focus();
      press("a", { metaKey: true });
      expect(bar()).toBeNull();
      search().blur();
      press("a", { metaKey: true });
      expect(bar()).toHaveTextContent("6 selected in 4 sections");
      fireEvent.input(search(), { target: { value: "" } });
      expect(checkedRuns(reviews)).toHaveLength(6);
      expect(runs(reviews)).toHaveLength(7);
      fireEvent.click(within(bar()!).getByRole("button", { name: "Clear" }));
      expect(bar()).toBeNull();

    } finally {
      removeCss();
    }
  });

  it("parks the selected reviews with one call, with Undo, removes them to Past reviews, which restores them, and reruns them", async () => {
    const host = renderWithFakeHost({ openOnReady: "/" });
    const reviews = await sections();
    const [first, second] = runs(reviews);
    const select = (...ids: string[]) => {
      for (const id of ids) fireEvent.click(reviews.querySelector(`[data-row="${id}"] .w-row-check`)!);
    };
    select(first, second);
    fireEvent.click(await barButton("Park all 2"));
    await said("Parked 2 reviews.");
    expect(host.calls("park")).toEqual([["--item", first, "--item", second]]);
    expect(bar()).toBeNull();
    await waitFor(() => expect(runsIn("Parked")).toEqual([first, second]));
    fireEvent.click(await enabledIn(() => within(screen.getByRole("status").parentElement!).getByRole("button", { name: "Undo" })));
    await waitFor(() => expect(runsIn("Parked")).toEqual([]));
    expect(host.calls("park").slice(1)).toEqual([["--item", first, "--item", second, "--undo"]]);

    select(first, second);
    fireEvent.click(await barButton("Remove all 2"));
    const confirm = await screen.findByRole("alertdialog", { name: "Remove 2 reviews from the list?" });
    fireEvent.click(within(confirm).getByRole("button", { name: "Remove 2 reviews" }));
    await said("Removed 2 reviews from the list.");
    await waitFor(() => expect(runs(reviews)).not.toContain(first));
    expect(runs(reviews)).not.toContain(second);
    expect(host.calls("remove")).toEqual([["--item", first, "--item", second]]);

    fireEvent.click(tab("Past reviews"));
    await list("Removed");
    expect(headings()).toEqual(["Removed · 2"]);
    press("a", { metaKey: true });
    expect(bar()).toHaveTextContent("2 selected in Removed");
    expect(barButtons()).toEqual(["Restore all 2 to the list", "Rerun all 2", "Clear"]);
    fireEvent.click(await barButton("Restore all 2 to the list"));
    await said(/^Restored 2 reviews to the list\.$/);
    await waitFor(() => expect(headings()).toEqual([]));
    expect(bar()).toBeNull();
    expect(host.calls("remove").slice(1)).toEqual([["--item", first, "--item", second, "--undo"]]);

    fireEvent.click(tab("Reviews"));
    const again = await sections();
    for (const id of [first, second]) fireEvent.click(again.querySelector(`[data-row="${id}"] .w-row-check`)!);
    fireEvent.click(await barButton("Rerun all 2"));
    await said("Queued 2 reruns; they start as slots free.");
    expect(host.calls("rerun")).toEqual([["--item", first, "--item", second]]);
  }, 30_000);

  it("keeps the reviews whose call failed selected, beside why, and says what the others did", async () => {
    const host = renderWithFakeHost({
      openOnReady: "/",
      refuse: (action, [run]) => (action === "rerun" && run === refused ? "whooper-rerun: gh can't reach GitHub" : null),
    });
    const reviews = await sections();
    const [first, refused] = runs(reviews);
    for (const box of boxes(reviews).slice(0, 2)) fireEvent.click(box);
    fireEvent.click(await barButton("Rerun all 2"));
    // The one rerun that worked says how it starts.
    await said(/^Queued a rerun of “.+”; it starts as a slot frees\.$/);
    expect(screen.getByRole("alert")).toHaveTextContent(`“${titleOf(refused)}”: whooper-rerun: gh can't reach GitHub`);
    expect(checkedRuns(reviews)).toEqual([refused]);
    expect(bar()).toHaveTextContent("1 selected in Ready to approve");
    expect(host.calls("rerun")).toEqual([["--item", first, "--item", refused]]);
  });
});

describe("the Processes tab's failed teardowns", () => {
  const failed = {
    id: "20310727T010246Z-12-1",
    kind: "review" as const,
    repo: "example-org/widgets",
    pr: 12,
    run_id: "20310727T010246Z-12",
    script: "/config/teardown.sh",
    folder: "/checkouts/example-org-widgets/0",
    log: "/state/cleanups/20310727T010246Z-12-1.log",
    why: "exited 3",
    at: "2031-07-27T10:00:00Z",
    log_tail: "stopping db\ndocker: daemon not running",
  };
  /** The failed cleanup as whooper processes lists it under stuck. */
  const stuck = {
    id: `cleanup:${failed.id}`,
    kind: "failed_teardown" as const,
    title: "widgets#12 · review teardown failed",
    detail: "/config/teardown.sh exited 3",
    at: failed.at,
    run_id: failed.run_id,
    repo: failed.repo,
    pr: failed.pr,
    cleanup: failed,
  };

  it("lists each failed cleanup with why and its log, and Clean up runs it again; one that succeeds leaves Stuck and the tab's count", async () => {
    const host = renderWithFakeHost({ openOnReady: "/", processes: { stuck: [stuck] } });
    expect(await screen.findByRole("heading", { name: "Reviews" })).toBeInTheDocument();
    await waitFor(() => expect(tab("Processes")).toHaveTextContent("Processes1"));
    fireEvent.click(tab("Processes"));
    expect(await screen.findByRole("heading", { name: "Processes" })).toBeInTheDocument();
    const item = await screen.findByRole("region", { name: "widgets#12 · review teardown failed" });
    expect(item).toHaveTextContent("exited 3");
    expect(item).toHaveTextContent("docker: daemon not running");

    fireEvent.click(within(item).getByRole("button", { name: "Clean up" }));
    await waitFor(() => expect(host.calls("cleanup")).toEqual([[failed.id, "--json"]]));
    expect(await screen.findByText("Nothing is stuck.")).toBeInTheDocument();
    // The tab stays, with no count once nothing is stuck.
    await waitFor(() => expect(tab("Processes").textContent).toBe("Processes"));
    fireEvent.click(tab("Reviews"));
    expect(await screen.findByRole("heading", { name: "Reviews" })).toBeInTheDocument();
    expect(tab("Processes").textContent).toBe("Processes");
  });

  it("keeps a cleanup that fails again, beside why", async () => {
    renderWithFakeHost({
      openOnReady: "/processes",
      processes: { stuck: [stuck] },
      refuse: (action) => (action === "cleanup" ? "whooper-cleanup: /config/teardown.sh exited 3; see the log" : null),
    });
    const item = await screen.findByRole("region", { name: "widgets#12 · review teardown failed" });
    fireEvent.click(within(item).getByRole("button", { name: "Clean up" }));
    expect(await within(item).findByText(/exited 3; see the log/)).toBeInTheDocument();
  });
});

// Prompting Time's plugin pane is often narrow, and the tabs beside a list once took half of it, so
// the header's Check now and the rows' menus fell off its edge. Below 48rem the tabs fold to the
// rail on every route, a click unfolds them, and each route opened folds them again.
describe("the tabs in a narrow page", () => {
  type Observed = { callback: ResizeObserverCallback; elements: Element[] };
  let observers: Observed[] = [];
  const original = globalThis.ResizeObserver;
  beforeEach(() => {
    observers = [];
    globalThis.ResizeObserver = class {
      #observed: Observed;
      constructor(callback: ResizeObserverCallback) {
        this.#observed = { callback, elements: [] };
        observers.push(this.#observed);
      }
      observe(element: Element) {
        this.#observed.elements.push(element);
      }
      unobserve(element: Element) {
        this.#observed.elements = this.#observed.elements.filter((other) => other !== element);
      }
      disconnect() {
        this.#observed.elements = [];
      }
    } as unknown as typeof ResizeObserver;
  });
  afterEach(() => {
    globalThis.ResizeObserver = original;
  });
  /** Says `element` is now `width` pixels wide to whatever observes it. */
  const resize = (element: Element, width: number) => {
    for (const observed of observers)
      if (observed.elements.includes(element))
        observed.callback([{ target: element, contentRect: { width } } as unknown as ResizeObserverEntry], {} as ResizeObserver);
    flush();
  };

  it("folds the tabs to the rail on a list's route, unfolds them on a click, and folds them again on the next route", async () => {
    renderWithFakeHost({ openOnReady: "/" });
    expect(await screen.findByRole("heading", { name: "Reviews" })).toBeInTheDocument();
    const app = document.querySelector(".w-app")!;
    expect(tab("Reviews")).toBeInTheDocument();
    resize(app, 500);
    expect(screen.queryByRole("navigation", { name: "Whooper" })).toBeNull();
    fireEvent.click(rail());
    fireEvent.click(tab("Past reviews"));
    expect(await screen.findByRole("heading", { name: "Past reviews" })).toBeInTheDocument();
    expect(screen.queryByRole("navigation", { name: "Whooper" })).toBeNull();
    expect(rail()).toBeInTheDocument();
    resize(app, 1000);
    expect(tab("Past reviews")).toHaveAttribute("aria-current", "page");
    expect(screen.queryByRole("button", { name: /^Whooper/, expanded: false })).toBeNull();
  }, 30_000);
});
