import { screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { NAME_RUN, RETRY_RUN } from "../fixtures";
import { expectCodeFits, usePageCss } from "../test/layout";
import { fireEvent, openReview, SLOW, walkthrough } from "../test/review";

// A long line of code once widened the walkthrough's column past the page in Prompting Time, with the
// prose centered far off to the right and clipped: these check that every grid around a diff keeps to
// its own width, so such a line scrolls in its diff.
let removeCss: () => void;
beforeEach(() => {
  removeCss = usePageCss();
});
afterEach(() => removeCss());

const diffs = () => waitFor(() => {
  if (!document.querySelector(".pt-diff")) throw new Error("no diff yet");
}, SLOW);

describe("the page's layout around code", () => {
  it("keeps the walkthrough's column and its layers to the column's width", async () => {
    openReview(RETRY_RUN);
    await walkthrough();
    await diffs();
    expectCodeFits(document.querySelector(".walk-column")!);
  }, 30_000);

  it("keeps changes no test would catch, in full, to its column's width", async () => {
    openReview(NAME_RUN);
    await walkthrough();
    const block = screen.getByRole("region", { name: "Changes no test would catch" });
    fireEvent.click(within(block).getByRole("button", { name: "Open all lines" }));
    await diffs();
    expectCodeFits(screen.getByRole("region", { name: "Changes no test would catch" }));
  }, 30_000);

  it("keeps the Diff view's files to the pane's width", async () => {
    openReview(RETRY_RUN);
    fireEvent.click(await screen.findByRole("button", { name: "Diff" }, SLOW));
    await diffs();
    expectCodeFits(document);
  }, 30_000);
});

// A long command in Checked once ran on past its column and over the words in Didn't check. jsdom
// measures nothing, so this checks the rules that keep it in its column: the columns stack once
// both don't fit at 16rem, each column and item may shrink below its longest word, and the words
// and the code break anywhere.
describe("what Whooper checked and didn't", () => {
  it("wraps a long command in its own column", async () => {
    openReview(NAME_RUN);
    await walkthrough();
    const section = screen.getByRole("region", { name: "What Whooper checked and didn't" });
    const command = within(section).getByText(/^go test -race \.\/internal\/projects -run/);
    const columns = section.querySelector(".walk-checks")!;
    expect(getComputedStyle(columns).gridTemplateColumns).toBe("repeat(auto-fit, minmax(min(16rem, 100%), 1fr))");
    const text = command.parentElement!;
    for (const element of [command.closest(".walk-checks > div")!, text])
      expect(getComputedStyle(element).getPropertyValue("min-inline-size")).toBe("0px");
    expect(getComputedStyle(text).getPropertyValue("overflow-wrap")).toBe("anywhere");
    expect(getComputedStyle(command).getPropertyValue("overflow-wrap")).toBe("anywhere");
    expect(getComputedStyle(command.closest("ul")!).gridTemplateColumns).toBe("minmax(0, 1fr)");
  }, 30_000);
});

// With the Ask panel open, a draft comment holding a code block with a long line once grew past the
// diff's edge, its prose and the code block's Copy cut off behind the panel: the comment's grid sized
// its one track to the code's longest line. jsdom measures nothing, so these check the rules that keep
// a comment to its box: one track that may shrink below its content, words that break anywhere.
describe("a comment beside the Ask panel", () => {
  it("keeps a draft comment, code block and all, to its own width in the walkthrough and the Diff", async () => {
    openReview(RETRY_RUN);
    await walkthrough();
    for (const [view, scope] of [["walkthrough", ".walkthrough"], ["Diff", ".w-review"]]) {
      if (view === "Diff") fireEvent.click(screen.getByRole("button", { name: "Diff" }));
      const body = await waitFor(() => {
        const found = document.querySelector(`${scope} .w-thread-body`);
        if (!found) throw new Error(`no draft comment in the ${view} yet`);
        return found;
      }, SLOW);
      expect(getComputedStyle(body.closest(".w-thread")!).gridTemplateColumns, view).toBe("minmax(0, 1fr)");
      expect(getComputedStyle(body).getPropertyValue("overflow-wrap"), view).toBe("anywhere");
      // Leave out wraps below the comment's meta rather than past a narrow column's edge.
      expect(getComputedStyle(body.closest(".w-thread")!.querySelector(".w-thread-head")!).flexWrap, view).toBe("wrap");
    }
  }, 30_000);

  it("keeps an answer in the Ask panel and on a failed review to their own width", () => {
    for (const name of ["ask-answer", "w-answer", "w-ask", "place-card", "w-thread"]) {
      const element = document.createElement("div");
      element.className = name;
      document.body.append(element);
      expect(getComputedStyle(element).gridTemplateColumns, name).toBe("minmax(0, 1fr)");
      element.remove();
    }
  });
});

// With the Ask panel open in a small window, the walkthrough's navigator, or the Diff view's list of
// files, once took half of what was left and squeezed the comments: each folds to its labeled rail
// while its view is too narrow for both, a click unfolds it, and widening again forgets that click.
describe("the outline beside a narrow review", () => {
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
      unobserve() {}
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

  it("folds the walkthrough's navigator to its rail below 52rem, and back above it", async () => {
    openReview(RETRY_RUN);
    await walkthrough();
    const view = document.querySelector(".walkthrough")!;
    expect(view).not.toHaveAttribute("data-rail");
    resize(view, 500);
    expect(view).toHaveAttribute("data-rail");
    expect(getComputedStyle(view).gridTemplateColumns).toBe("2.25rem minmax(0, 1fr)");
    fireEvent.click(within(view as HTMLElement).getByRole("button", { name: /^Walkthrough/ }));
    expect(view).not.toHaveAttribute("data-rail");
    resize(view, 1000);
    resize(view, 500);
    expect(view).toHaveAttribute("data-rail");
    resize(view, 1000);
    expect(view).not.toHaveAttribute("data-rail");
  }, 30_000);

  it("folds the Diff view's list of files to a rail that says its counts below 48rem", async () => {
    openReview(RETRY_RUN);
    fireEvent.click(await screen.findByRole("button", { name: "Diff" }, SLOW));
    const files = await screen.findByRole("navigation", { name: "Changed files" }, SLOW);
    const review = files.closest(".w-review")!;
    const body = review.querySelector(".w-body")!;
    resize(review, 500);
    expect(screen.queryByRole("navigation", { name: "Changed files" })).toBeNull();
    expect(body).toHaveAttribute("data-rail");
    expect(getComputedStyle(body).gridTemplateColumns).toBe("2.25rem minmax(0, 1fr)");
    const rail = screen.getByRole("button", { name: "2 files · 1 comments" });
    fireEvent.click(rail);
    const list = screen.getByRole("navigation", { name: "Changed files" });
    fireEvent.click(within(list).getByRole("button", { name: "Fold the changed files" }));
    expect(screen.getByRole("button", { name: "2 files · 1 comments" })).toBeInTheDocument();
    resize(review, 1000);
    expect(screen.getByRole("navigation", { name: "Changed files" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Fold the changed files" })).toBeNull();
  }, 30_000);
});
