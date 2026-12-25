import { screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { RETRY_RUN } from "../fixtures";
import { fireEvent, openReview, SLOW, walkthrough } from "../test/review";

// jsdom has no IntersectionObserver, so every layer file draws at once in the other tests; this one
// stands one in that says a placeholder came near the screen only when the test says so.
type Seen = { target: Element; isIntersecting: boolean };
let callbacks: ((entries: Seen[]) => void)[] = [];
const comeNear = (element: Element) => {
  for (const callback of callbacks) callback([{ target: element, isIntersecting: true }]);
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
    callbacks = [];
    (globalThis as { IntersectionObserver?: unknown }).IntersectionObserver = class {
      constructor(callback: (entries: Seen[]) => void) {
        callbacks.push(callback);
      }
      observe() {}
      unobserve() {}
      disconnect() {}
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
    comeNear(document.querySelector('[data-pending][data-path="src/client.rs"]')!);
    await waitFor(() => expect(pending()).toEqual(["src/retry.rs"]));
    expect(document.querySelector('[data-layer="l2"] .walk-file[data-path="src/client.rs"]')).not.toHaveAttribute("data-pending");
    // Line 1 of retry.rs shows only in layer 1, which isn't drawn: the find bar counts it and draws it.
    fireEvent.keyDown(document.body, { key: "f", metaKey: true });
    fireEvent.input(within(bar()).getByRole("textbox", { name: "Find in this review" }), { target: { value: "pub struct RetryPolicy" } });
    await waitFor(() => expect(pending()).toEqual([]), SLOW);
    await waitFor(() => expect(current()?.closest("[data-line]")?.textContent).toContain("pub struct RetryPolicy"), SLOW);
  }, 30_000);
});
