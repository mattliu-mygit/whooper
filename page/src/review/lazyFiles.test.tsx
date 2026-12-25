import { screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { RETRY_RUN } from "../fixtures";
import { fireEvent, openReview, SLOW, walkthrough } from "../test/review";

// jsdom has no IntersectionObserver, so every layer file's Diff draws at once in the other tests;
// this one stands one in that says a Diff came near the screen only when the test says so.
type Watcher = { callback: (entries: unknown[]) => void; watched: Set<Element> };
let watchers: Watcher[] = [];
/** Says the Diff inside `file`, a layer file, came near the screen from below it. */
const comeNear = (file: Element) => {
  for (const watcher of watchers) {
    const target = [...watcher.watched].find((element) => file.contains(element));
    if (target) watcher.callback([{ target, isIntersecting: true, boundingClientRect: { bottom: 5000 }, rootBounds: { top: 0 } }]);
  }
  flush();
};

const pending = () => [...document.querySelectorAll("[data-pending]")].map((element) => element.getAttribute("data-path"));
const bar = () => screen.getByRole("search", { name: "Find in this review" });
const current = () =>
  document.querySelector("[data-find-current]") ??
  [...document.querySelectorAll("diffs-container")].map((host) => host.shadowRoot?.querySelector("[data-find-current]")).find(Boolean) ??
  null;

describe("the walkthrough's layer files", () => {
  beforeEach(() => {
    watchers = [];
    (globalThis as { IntersectionObserver?: unknown }).IntersectionObserver = class {
      private watcher: Watcher;
      constructor(callback: (entries: unknown[]) => void) {
        this.watcher = { callback, watched: new Set() };
        watchers.push(this.watcher);
      }
      observe(element: Element) {
        this.watcher.watched.add(element);
      }
      unobserve(element: Element) {
        this.watcher.watched.delete(element);
      }
      disconnect() {
        this.watcher.watched.clear();
      }
    };
  });
  afterEach(() => {
    delete (globalThis as { IntersectionObserver?: unknown }).IntersectionObserver;
  });

  it("draw once they come near the screen, or once a find match in one is shown, and stay drawn", async () => {
    openReview(RETRY_RUN);
    await walkthrough();
    await waitFor(() => expect(pending()).toEqual(["src/retry.rs", "src/client.rs"]), SLOW);
    expect(document.querySelector('[data-layer="l1"] diffs-container')).toBeNull();
    comeNear(document.querySelector('[data-layer="l2"] [data-pending][data-path="src/client.rs"]')!);
    await waitFor(() => expect(pending()).toEqual(["src/retry.rs"]));
    expect(document.querySelector('[data-layer="l2"] .walk-file[data-path="src/client.rs"]')).not.toHaveAttribute("data-pending");
    // Line 1 of retry.rs shows only in layer 1, which isn't drawn: the find bar counts it and draws it.
    fireEvent.keyDown(document.body, { key: "f", metaKey: true });
    fireEvent.input(within(bar()).getByRole("textbox", { name: "Find in this review" }), { target: { value: "pub struct RetryPolicy" } });
    await waitFor(() => expect(pending()).toEqual([]), SLOW);
    await waitFor(() => expect(current()?.closest("[data-line]")?.textContent).toContain("pub struct RetryPolicy"), SLOW);
  }, 30_000);

  it("draw at once when the navigator opens a place in one", async () => {
    openReview(RETRY_RUN);
    const nav = await walkthrough();
    await waitFor(() => expect(pending()).toEqual(["src/retry.rs", "src/client.rs"]), SLOW);
    fireEvent.click(within(nav).getByRole("button", { name: /^1The delay doubles without a cap/ }));
    await waitFor(() => expect(pending()).toEqual(["src/client.rs"]), SLOW);
    await waitFor(() => expect(document.querySelector('[data-layer="l1"] .walk-file[data-path="src/retry.rs"] diffs-container')?.shadowRoot?.querySelector("[data-line]")).toBeTruthy(), SLOW);
  }, 30_000);
});
