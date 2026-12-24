import { screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { describe, expect, it } from "vitest";
import { RETRY_RUN, retryExplainer, retryOverview } from "../fixtures";
import { renderWithFakeHost } from "../test/connect";
import { fireEvent, openReview, sectionFold, SLOW, walkthrough } from "../test/review";
import { getStatus } from "../test/status";

// Find in the review, ⌘F: jsdom has no CSS Custom Highlight API, so these tests see the fallback,
// the element holding each match marked; check:webkit sees the highlights.

const bar = () => screen.getByRole("search", { name: "Find in this review" });
const input = () => within(bar()).getByRole("textbox", { name: "Find in this review" }) as HTMLInputElement;
const count = () => getStatus(bar()).textContent;
const findKey = (target: Element = document.activeElement ?? document.body, init: object = {}) => fireEvent.keyDown(target, { key: "f", metaKey: true, ...init });
const search = (query: string) => fireEvent.input(input(), { target: { value: query } });
const pause = async (ms: number) => {
  await new Promise((resolve) => setTimeout(resolve, ms));
  flush();
};
/** The current match's element, in the page or in a diff's shadow root. */
const current = () =>
  document.querySelector("[data-find-current]") ??
  [...document.querySelectorAll("diffs-container")].map((host) => host.shadowRoot?.querySelector("[data-find-current]")).find(Boolean) ??
  null;
const codeDrawn = () => waitFor(() => expect([...document.querySelectorAll("diffs-container")].every((host) => host.shadowRoot?.querySelector("[data-line]"))).toBe(true), SLOW);
/** Gives every element `name` from `get`, and returns what puts the old one back. */
const stub = (proto: object, name: string, get: (this: HTMLElement) => number) => {
  const old = Object.getOwnPropertyDescriptor(proto, name);
  Object.defineProperty(proto, name, { configurable: true, get });
  return () => (old ? Object.defineProperty(proto, name, old) : delete (proto as Record<string, unknown>)[name]);
};
const total = () => Number(count()!.split(" of ")[1]);
const at = () => Number(count()!.split(" of ")[0]);

describe("find in the review", () => {
  it("opens on ⌘F with the focus in its box, selects the query on ⌘F again, and Esc closes it and puts the focus back", async () => {
    openReview(RETRY_RUN);
    await walkthrough();
    const tab = screen.getByRole("tab", { name: /The delay doubles/ });
    tab.focus();
    findKey(tab);
    await waitFor(() => expect(document.activeElement).toBe(input()));
    search("policy");
    await waitFor(() => expect(count()).toMatch(/^1 of \d+$/));
    expect(current()).not.toBeNull();
    input().setSelectionRange(6, 6);
    findKey(input());
    expect([input().selectionStart, input().selectionEnd]).toEqual([0, 6]);
    fireEvent.keyDown(input(), { key: "Escape" });
    expect(screen.queryByRole("search", { name: "Find in this review" })).toBeNull();
    expect(document.activeElement).toBe(tab);
    expect(current()).toBeNull();
    expect(document.querySelector("[data-find-hit]")).toBeNull();
    // It opens again with the last query and its matches.
    findKey(tab);
    await waitFor(() => expect(input().value).toBe("policy"));
    await waitFor(() => expect(count()).toMatch(/^1 of \d+$/));
  }, 30_000);

  it("counts matches in any case and steps with Enter, ⌘G, Shift+Enter, and ⇧⌘G, wrapping at the ends", async () => {
    openReview(RETRY_RUN);
    await walkthrough();
    await codeDrawn();
    findKey();
    search("POLICY");
    await waitFor(() => expect(count()).toMatch(/^1 of \d+$/));
    const n = total();
    // The summary's RetryPolicy, the layer's title and intent, and the code's lines, at least.
    expect(n).toBeGreaterThanOrEqual(4);
    expect(current()!.textContent).toMatch(/policy/i);
    expect(document.querySelectorAll("[data-find-hit]").length).toBeGreaterThan(1);
    fireEvent.keyDown(input(), { key: "Enter" });
    expect(count()).toBe(`2 of ${n}`);
    fireEvent.keyDown(document.body, { key: "g", metaKey: true });
    expect(count()).toBe(`3 of ${n}`);
    fireEvent.keyDown(document.body, { key: "g", metaKey: true, shiftKey: true });
    expect(count()).toBe(`2 of ${n}`);
    fireEvent.keyDown(input(), { key: "Enter", shiftKey: true });
    fireEvent.keyDown(input(), { key: "Enter", shiftKey: true });
    expect(count()).toBe(`${n} of ${n}`);
    search("no such words anywhere");
    expect(count()).toBe("No matches");
    expect(current()).toBeNull();
  }, 30_000);

  it("finds a place to look that isn't selected, and selects it", async () => {
    openReview(RETRY_RUN);
    await walkthrough();
    findKey();
    search("twice more");
    await waitFor(() => expect(screen.getByRole("tab", { name: /Five attempts/ })).toHaveAttribute("aria-selected", "true"));
    await waitFor(() => expect(current()?.textContent).toContain("twice more"));
    expect(count()).toBe("1 of 1");
    expect(current()!.closest('[role="tabpanel"]')).not.toBeNull();
  }, 30_000);

  it("finds what a place not selected says it risks", async () => {
    const overview = retryOverview();
    const { reason: _, ...place } = overview.places[1];
    overview.places[1] = { ...place, does: "Sends the upload.", risk: "A flaky server sees five tries.", check: "The server's rate limit." };
    openReview(RETRY_RUN, { overview });
    await walkthrough();
    findKey();
    search("five tries");
    await waitFor(() => expect(current()?.textContent).toContain("five tries"));
    expect(screen.getByRole("tab", { name: /Five attempts/ })).toHaveAttribute("aria-selected", "true");
    expect(count()).toBe("1 of 1");
  }, 30_000);

  it("finds what Whooper didn't check while that part is folded, and opens it", async () => {
    openReview(RETRY_RUN);
    await walkthrough();
    const fold = screen.getByRole("button", { name: /What Whooper checked and didn't/ });
    expect(fold).toHaveAttribute("aria-expanded", "false");
    findKey();
    search("integration suite");
    await waitFor(() => expect(fold).toHaveAttribute("aria-expanded", "true"));
    await waitFor(() => expect(current()?.textContent).toContain("integration suite"));
    expect(count()).toBe("1 of 1");
  }, 30_000);

  it("finds what the selected place says while Places to look is folded, and opens the section", async () => {
    openReview(RETRY_RUN);
    await walkthrough();
    const fold = sectionFold("places");
    fireEvent.click(fold);
    expect(fold).toHaveAttribute("aria-expanded", "false");
    findKey();
    search("stop growing");
    await waitFor(() => expect(fold).toHaveAttribute("aria-expanded", "true"));
    await waitFor(() => expect(current()?.closest('[data-part="places"]')).not.toBeNull());
    expect(count()).toBe("1 of 1");
  }, 30_000);

  it("finds a place not selected while Places to look is folded, and opens the section and selects the place", async () => {
    openReview(RETRY_RUN);
    await walkthrough();
    const fold = sectionFold("places");
    fireEvent.click(fold);
    findKey();
    search("twice more");
    await waitFor(() => expect(fold).toHaveAttribute("aria-expanded", "true"));
    await waitFor(() => expect(screen.getByRole("tab", { name: /Five attempts/ })).toHaveAttribute("aria-selected", "true"));
    await waitFor(() => expect(current()?.textContent).toContain("twice more"));
    expect(count()).toBe("1 of 1");
  }, 30_000);

  it("finds About this PR's words while it is folded, and opens it", async () => {
    openReview(RETRY_RUN, { overview: { ...retryOverview(), explainer: retryExplainer() } });
    await walkthrough();
    const fold = sectionFold("explainer");
    fireEvent.click(fold);
    expect(fold).toHaveAttribute("aria-expanded", "false");
    findKey();
    search("on a train");
    await waitFor(() => expect(fold).toHaveAttribute("aria-expanded", "true"));
    await waitFor(() => expect(current()?.closest('[data-part="explainer"]')).not.toBeNull());
    expect(count()).toBe("1 of 1");
  }, 30_000);

  it("finds a folded layer while the layers are folded, and opens both", async () => {
    const overview = retryOverview();
    overview.layers[1].read_hint = "skip";
    openReview(RETRY_RUN, { overview });
    await walkthrough();
    const fold = sectionFold("layers");
    fireEvent.click(fold);
    findKey();
    search("gives way");
    await waitFor(() => expect(fold).toHaveAttribute("aria-expanded", "true"));
    await waitFor(() => expect(document.querySelector('[data-layer="l2"]')).not.toHaveAttribute("data-folded"));
    await waitFor(() => expect(current()?.closest('[data-layer="l2"]')).not.toBeNull());
    expect(count()).toBe("1 of 1");
  }, 30_000);

  it("shows all of the description when the current match is below its cut", async () => {
    // jsdom lays nothing out: the description runs past its cut, and its last line, "Fixes #118.", sits below it.
    const restore = [
      stub(HTMLElement.prototype, "scrollHeight", function (this: HTMLElement) {
        return this.classList.contains("walk-description") ? 400 : 0;
      }),
      stub(HTMLElement.prototype, "clientHeight", function (this: HTMLElement) {
        return this.classList.contains("walk-description") ? 160 : 0;
      }),
    ];
    const rangeBox = Range.prototype.getBoundingClientRect;
    const elementBox = Element.prototype.getBoundingClientRect;
    Range.prototype.getBoundingClientRect = function () {
      return new DOMRect(0, 300, 100, 20);
    };
    Element.prototype.getBoundingClientRect = function (this: Element) {
      return this.classList.contains("walk-description") ? new DOMRect(0, 0, 100, 160) : elementBox.call(this);
    };
    try {
      openReview(RETRY_RUN);
      await walkthrough();
      const more = await screen.findByRole("button", { name: "Show all" }, SLOW);
      findKey();
      search("Fixes #118");
      await waitFor(() => expect(more).toHaveAttribute("aria-expanded", "true"));
      expect(more).toHaveTextContent("Show less");
      expect(count()).toBe("1 of 1");
    } finally {
      restore.forEach((undo) => undo());
      Range.prototype.getBoundingClientRect = rangeBox;
      Element.prototype.getBoundingClientRect = elementBox;
    }
  }, 30_000);

  it("finds the words and code of a folded layer, and unfolds it", async () => {
    const overview = retryOverview();
    overview.layers[1].read_hint = "skip";
    openReview(RETRY_RUN, { overview });
    await walkthrough();
    const layer = () => document.querySelector('[data-layer="l2"]')!;
    expect(layer()).toHaveAttribute("data-folded");
    findKey();
    search("gives way");
    await waitFor(() => expect(layer()).not.toHaveAttribute("data-folded"));
    await waitFor(() => expect(current()?.closest('[data-layer="l2"]')).not.toBeNull());
    expect(count()).toBe("1 of 1");
  }, 30_000);

  it("finds a draft comment in a file two folded layers show once, in the first", async () => {
    const overview = retryOverview();
    overview.layers[0].read_hint = "skip";
    overview.layers.push({ id: "l3", title: "The delay, again", intent: "Read with its caller.", read_hint: "skip", ranges: [{ path: "src/retry.rs", start_line: 6, end_line: 8 }] });
    openReview(RETRY_RUN, { overview });
    await walkthrough();
    findKey();
    // The draft comment on line 7, which both layers' lines hold: once in Places to look, by place 1, and once in layer 1.
    search("after 64 attempts");
    await waitFor(() => expect(count()).toBe("1 of 2"), SLOW);
  }, 30_000);

  it("finds code in a file the Diff doesn't show, opens it, and marks the match in the drawn line; the walkthrough's count switches to it", async () => {
    openReview(RETRY_RUN);
    await walkthrough();
    fireEvent.click(screen.getByRole("button", { name: "Diff" }));
    const file = (name: string) => within(screen.getByRole("navigation", { name: "Changed files" })).getByRole("button", { name: new RegExp(name) });
    await waitFor(() => expect(file("retry.rs")).toHaveAttribute("aria-current", "true"), SLOW);
    findKey();
    search("try_once(body)");
    await waitFor(() => expect(file("client.rs")).toHaveAttribute("aria-current", "true"), SLOW);
    await waitFor(() => expect(current()?.closest("[data-line]")?.textContent).toContain("try_once(body)"), SLOW);
    expect(count()).toBe("1 of 1");
    // The place's code and the layer's code in the walkthrough.
    const other = within(bar()).getByRole("button", { name: "Walkthrough: 2" });
    fireEvent.click(other);
    await walkthrough();
    await waitFor(() => expect(count()).toMatch(/^\d of 2$/), SLOW);
    await waitFor(() => expect(current()?.closest("[data-line]")?.textContent).toContain("try_once(body)"), SLOW);
  }, 30_000);

  it("keeps the current match while a live read adds matches", async () => {
    const host = openReview(RETRY_RUN);
    await walkthrough();
    fireEvent.click(screen.getByRole("button", { name: "Diff" }));
    await codeDrawn();
    findKey();
    search("policy");
    await waitFor(() => expect(count()).toMatch(/^1 of \d+$/), SLOW);
    const line = () => current()?.closest("[data-line]")?.textContent;
    // The code's "impl RetryPolicy {", line 5.
    for (let i = 0; i < total() && line() !== "impl RetryPolicy {"; i++) fireEvent.keyDown(input(), { key: "Enter" });
    expect(line()).toBe("impl RetryPolicy {");
    const before = { at: at(), total: total() };
    // A comment under the file's first line, before the current match, which draws the file anew, read
    // while the focus stays in the find box; then one on the file the Diff doesn't show, after it.
    host.changeFromElsewhere(RETRY_RUN, "add", "src/retry.rs", "RIGHT", "1", "Name the policy for what it retries.");
    await waitFor(() => expect(total()).toBe(before.total + 1), SLOW);
    expect(at()).toBe(before.at + 1);
    expect(line()).toBe("impl RetryPolicy {");
    host.changeFromElsewhere(RETRY_RUN, "add", "src/client.rs", "RIGHT", "3", "Another policy note.");
    await waitFor(() => expect(total()).toBe(before.total + 2), SLOW);
    expect(at()).toBe(before.at + 1);
    expect(line()).toBe("impl RetryPolicy {");
    expect(document.activeElement).toBe(input());
  }, 30_000);

  it("leaves a draft editor's text, caret, and focus as they were", async () => {
    openReview(RETRY_RUN);
    await walkthrough();
    fireEvent.click(screen.getByRole("button", { name: "Diff" }));
    await codeDrawn();
    const card = await screen.findByRole("region", { name: "Draft comment on retry.rs:7" }, SLOW);
    fireEvent.click(within(card).getByRole("button", { name: "Edit" }));
    const box = within(card).getByRole("textbox", { name: "Comment" }) as HTMLTextAreaElement;
    box.focus();
    fireEvent.input(box, { target: { value: "Half typed policy note" } });
    box.setSelectionRange(4, 9);
    findKey(box);
    await waitFor(() => expect(document.activeElement).toBe(input()));
    search("policy");
    await waitFor(() => expect(count()).toMatch(/of/));
    fireEvent.keyDown(input(), { key: "Enter" });
    fireEvent.keyDown(input(), { key: "Enter" });
    await pause(300);
    fireEvent.keyDown(input(), { key: "Escape" });
    expect(document.activeElement).toBe(box);
    expect(box.isConnected).toBe(true);
    expect(box.value).toBe("Half typed policy note");
    expect([box.selectionStart, box.selectionEnd]).toEqual([4, 9]);
  }, 30_000);
});

describe("⌘F in the lists", () => {
  it("focuses the list's search box, its text selected", async () => {
    renderWithFakeHost({ openOnReady: "/" });
    const box = (await screen.findByRole("searchbox", { name: "Search reviews" }, SLOW)) as HTMLInputElement;
    fireEvent.input(box, { target: { value: "cache" } });
    box.blur();
    findKey(document.body);
    expect(document.activeElement).toBe(box);
    expect([box.selectionStart, box.selectionEnd]).toEqual([0, 5]);
  }, 30_000);
});
