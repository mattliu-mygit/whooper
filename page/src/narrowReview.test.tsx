import { screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { fireEvent, openReview, SLOW, walkthrough } from "./test/review";

// Prompting Time's plugin pane is often narrow, where a review's header once stacked five rows of
// buttons and three vertical rails, the tabs', the walkthrough navigator's, and the Ask panel's,
// took a quarter of the width.
const RUN = "20310727T020000Z-131";

describe("a review in a narrow pane", () => {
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

  it("folds Park and Remove into the header's ⋯ menu, which runs them, and keeps a Rerun review that is due", async () => {
    const host = openReview(RUN);
    await walkthrough();
    const header = document.querySelector(".w-review-header")!;
    await screen.findByRole("button", { name: "Park" }, SLOW);
    resize(header, 400);
    expect(screen.queryByRole("button", { name: "Park" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Remove" })).toBeNull();
    // The PR has new commits since the review, so Rerun review, what to do next, stays a button.
    expect(screen.getByRole("button", { name: "Rerun review" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "More actions for this review" }));
    const menu = await screen.findByRole("menu");
    expect(within(menu).getAllByRole("menuitem").map((item) => item.textContent)).toEqual(["Park", "Remove"]);
    fireEvent.click(within(menu).getByRole("menuitem", { name: "Park" }));
    await waitFor(() => expect(host.calls("park")).toEqual([[RUN]]));
    // A wide header shows them as buttons again.
    resize(header, 900);
    expect(screen.getByRole("button", { name: "Remove" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "More actions for this review" })).toBeNull();
  }, 30_000);

  it("puts the walkthrough's and the Ask panel's rails in the page's one rail", async () => {
    openReview(RUN);
    await walkthrough();
    resize(document.querySelector(".w-app")!, 440);
    resize(document.querySelector(".walkthrough")!, 360);
    const rail = document.querySelector(".w-rails")!;
    expect(within(rail as HTMLElement).getByRole("button", { name: /^Wooper/ })).toBeInTheDocument();
    expect(within(rail as HTMLElement).getByRole("button", { name: /^Walkthrough/ })).toBeInTheDocument();
    expect(within(rail as HTMLElement).getByRole("button", { name: "Ask · PR · A" })).toBeInTheDocument();
    // Each opens what it did beside the review.
    fireEvent.click(within(rail as HTMLElement).getByRole("button", { name: "Ask · PR · A" }));
    expect(await screen.findByRole("complementary", { name: "Ask about this PR" })).toBeInTheDocument();
    // In a wide page the Ask panel's rail is the review's own again.
    fireEvent.click(screen.getByRole("button", { name: "Fold the Ask panel" }));
    resize(document.querySelector(".w-app")!, 1400);
    expect(within(document.querySelector(".w-rails") as HTMLElement).queryByRole("button", { name: "Ask · PR · A" })).toBeNull();
    expect(screen.getByRole("button", { name: "Ask · PR · A" })).toBeInTheDocument();
  }, 30_000);
});

describe("the Ask panel's focus", () => {
  it("returns to the rail that opens it when Esc or » folds it", async () => {
    openReview(RUN);
    await walkthrough();
    const open = () => {
      fireEvent.click(screen.getByRole("button", { name: "Ask · PR · A" }));
      return screen.getByRole("complementary", { name: "Ask about this PR" });
    };
    fireEvent.keyDown(open(), { key: "Escape" });
    await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("button", { name: "Ask · PR · A" })));
    fireEvent.click(within(open()).getByRole("button", { name: "Fold the Ask panel" }));
    await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("button", { name: "Ask · PR · A" })));
  }, 30_000);
});
