import { screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { RETRY_RUN } from "../fixtures";
import { fireEvent, openReview, SLOW, walkthrough } from "../test/review";

// jsdom has no IntersectionObserver, so every layer file's Diff draws at once in the other tests;
// this one stands one in that says a Diff came near the screen only when the test says so.
type Watcher = { callback: (entries: unknown[]) => void; watched: Set<Element>; margin: string };
let watchers: Watcher[] = [];
/** Says the Diff inside `file`, a layer file, came near the screen from below it. */
const comeNear = (file: Element) => {
  for (const watcher of watchers) {
    const target = [...watcher.watched].find((element) => file.contains(element));
    if (target) watcher.callback([{ target, isIntersecting: true, boundingClientRect: { bottom: 5000 }, rootBounds: { top: 0 } }]);
  }
  flush();
};

/** Says `file`, a layer file, is now more than FAR_SCREENS screens from the view, or back within them. */
const farFrom = (file: Element, far = true) => {
  for (const watcher of watchers) if (watcher.margin.includes("%") && watcher.watched.has(file)) watcher.callback([{ target: file, isIntersecting: !far }]);
  flush();
};
const fileIn = (layer: string, path: string) => document.querySelector(`[data-layer="${layer}"] .walk-file[data-path="${path}"]`)!;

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
      constructor(callback: (entries: unknown[]) => void, options?: { rootMargin?: string }) {
        this.watcher = { callback, watched: new Set(), margin: options?.rootMargin ?? "" };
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

  it("undraw far from the view to a box of their height, which find still searches, and draw again as they come back", async () => {
    openReview(RETRY_RUN);
    await walkthrough();
    await waitFor(() => expect(pending()).toEqual(["src/retry.rs", "src/client.rs"]), SLOW);
    const client = () => fileIn("l2", "src/client.rs");
    comeNear(client());
    await waitFor(() => expect(client().querySelector("diffs-container")).not.toBeNull());
    farFrom(client());
    expect(client()).toHaveAttribute("data-undrawn");
    expect(client().querySelector("diffs-container")).toBeNull();
    expect(pending()).toEqual(["src/retry.rs", "src/client.rs"]);
    // Back within reach, it draws at once, without waiting to come near the screen.
    farFrom(client(), false);
    await waitFor(() => expect(client().querySelector("diffs-container")?.shadowRoot?.querySelector("[data-line]")).toBeTruthy(), SLOW);
    expect(client()).not.toHaveAttribute("data-undrawn");
    // Drawn, find counts its matches; undrawn again, it counts the same, and stepping to the one in it draws it.
    fireEvent.keyDown(document.body, { key: "f", metaKey: true });
    const query = within(bar()).getByRole("textbox", { name: "Find in this review" });
    fireEvent.input(query, { target: { value: "retry(&policy, body)" } });
    await waitFor(() => expect(current()?.closest("[data-line]")?.textContent).toContain("retry(&policy, body)"), SLOW);
    const total = () => /of (\d+)/.exec(bar().textContent ?? "")?.[1];
    const counted = total();
    expect(counted).toBe("2");
    fireEvent.input(query, { target: { value: "" } });
    farFrom(client());
    expect(client().querySelector("diffs-container")).toBeNull();
    fireEvent.input(query, { target: { value: "retry(&policy, body)" } });
    await waitFor(() => expect(total()).toBe(counted), SLOW);
    for (let tries = 0; tries < 4 && client().hasAttribute("data-undrawn"); tries++) {
      fireEvent.keyDown(query, { key: "Enter" });
      flush();
    }
    await waitFor(() => expect(client().querySelector("diffs-container")?.shadowRoot?.querySelector("[data-line]")).toBeTruthy(), SLOW);
  }, 30_000);

  it("stay drawn while the walkthrough is hidden, where every file reads as far from a view it doesn't have", async () => {
    openReview(RETRY_RUN);
    await walkthrough();
    await waitFor(() => expect(pending()).toEqual(["src/retry.rs", "src/client.rs"]), SLOW);
    const client = () => fileIn("l2", "src/client.rs");
    comeNear(client());
    await waitFor(() => expect(client().querySelector("diffs-container")).not.toBeNull());
    const scroller = client().closest(".walk-scroll")!;
    Object.defineProperty(scroller, "checkVisibility", { value: () => false, configurable: true });
    farFrom(client());
    expect(client()).not.toHaveAttribute("data-undrawn");
    expect(client().querySelector("diffs-container")).not.toBeNull();
    // Shown again, the observer's next news of it counts: it comes near, which changes nothing, and
    // then far, which undraws it.
    Object.defineProperty(scroller, "checkVisibility", { value: () => true, configurable: true });
    farFrom(client(), false);
    expect(client()).not.toHaveAttribute("data-undrawn");
    farFrom(client());
    expect(client()).toHaveAttribute("data-undrawn");
  }, 30_000);

  it("keep a file drawn while the reader works in it", async () => {
    openReview(RETRY_RUN);
    const nav = await walkthrough();
    // A place opened from the navigator shows its reason in retry.rs.
    fireEvent.click(within(nav).getByRole("button", { name: /^1The delay doubles without a cap/ }));
    const retry = () => fileIn("l1", "src/retry.rs");
    await waitFor(() => expect(retry().querySelector("diffs-container")?.shadowRoot?.querySelector("[data-line]")).toBeTruthy(), SLOW);
    farFrom(retry());
    expect(retry()).not.toHaveAttribute("data-undrawn");
    expect(retry().querySelector("diffs-container")).not.toBeNull();
  }, 30_000);
});
