import { screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { NAME_RUN, RETRY_RUN } from "../fixtures";
import { expectCodeFits, usePageCss } from "../test/layout";
import { fireEvent, follows, openReview, SLOW, walkthrough } from "../test/review";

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

// The walkthrough's links, such as Explain this PR, were in the code's font, as if they were code.
describe("the walkthrough's links", () => {
  it("are in the page's font, and only a link that names code, such as a file and line, is in the code's", async () => {
    openReview(RETRY_RUN);
    await walkthrough();
    const explain = await screen.findByRole("button", { name: "Explain this PR" }, SLOW);
    const links = [explain, ...document.querySelectorAll<HTMLElement>(".walk-link:not(.walk-more)")];
    expect(links.length).toBeGreaterThan(1);
    for (const link of links) expect(getComputedStyle(link).fontFamily, link.textContent!).toBe("var(--s-font-body)");
    const code = document.createElement("button");
    code.className = "walk-link walk-link-code";
    document.body.append(code);
    expect(getComputedStyle(code).fontFamily).toBe("var(--s-code-font-family)");
    code.remove();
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
      // Leave out and Edit wrap below the comment's meta, and among themselves, rather than past a narrow column's edge.
      const head = body.closest(".w-thread")!.querySelector(".w-thread-head")!;
      expect(getComputedStyle(head).flexWrap, view).toBe("wrap");
      const buttons = head.querySelector(".w-thread-buttons")!;
      expect([...buttons.querySelectorAll("button")].map((button) => button.textContent), view).toEqual(["Leave out", "Edit"]);
      expect(getComputedStyle(buttons).flexWrap, view).toBe("wrap");
      expect(getComputedStyle(buttons).getPropertyValue("min-inline-size"), view).toBe("0px");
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

// An answer's table in the Ask panel once squeezed its columns until "Line" read one letter a line and
// 54 split in two, and a command in its code broke at "grep -": the UI's Markdown breaks words
// anywhere, which lets each cell shrink below its longest word. jsdom measures nothing, so this checks
// the rules: Markdown breaks a word only when it can't fit a line by itself, a table scrolls in its own
// box, a header stays on one line, and code breaks at its spaces first.
describe("Markdown's tables and code", () => {
  it("keeps a table's words and headers whole, scrolling the table sideways, and breaks inline code at its spaces first", () => {
    const answer = document.createElement("div");
    answer.className = "sc-message-body";
    answer.innerHTML = `<div class="pt-markdown"><p>Run <code>grep -n "compatibility extends through"</code>.</p>
      <div class="pt-markdown-table"><table><thead><tr><th>Line</th><th>What it does</th></tr></thead>
      <tbody><tr><td>54</td><td>Keeps the old slug</td></tr></tbody></table></div></div>`;
    document.body.append(answer);
    try {
      const markdown = answer.querySelector(".pt-markdown")!;
      expect(getComputedStyle(markdown).getPropertyValue("overflow-wrap")).toBe("break-word");
      const box = getComputedStyle(answer.querySelector(".pt-markdown-table")!);
      expect(box.overflowX).toBe("auto");
      expect(box.getPropertyValue("max-inline-size")).toBe("100%");
      for (const cell of answer.querySelectorAll("th, td")) {
        const style = getComputedStyle(cell);
        expect(style.getPropertyValue("overflow-wrap"), cell.textContent!).toBe("break-word");
        expect(style.wordBreak, cell.textContent!).toBe("normal");
        expect(style.getPropertyValue("min-inline-size"), cell.textContent!).toMatch(/^[1-9][\d.]*px$/);
      }
      expect(getComputedStyle(answer.querySelector("th")!).whiteSpace).toBe("nowrap");
      expect(getComputedStyle(answer.querySelector("td")!).whiteSpace).not.toBe("nowrap");
      const code = getComputedStyle(answer.querySelector("p code")!);
      expect(code.getPropertyValue("overflow-wrap")).toBe("break-word");
      expect(code.wordBreak).toBe("normal");
    } finally {
      answer.remove();
    }
  });
});

// The before-and-after table once broke "Before" into letters in a narrow column beside a wide Ask
// panel, its cells breaking anywhere.
describe("the before-and-after table", () => {
  it("keeps its words whole and scrolls sideways in its own box", async () => {
    openReview(NAME_RUN);
    await walkthrough();
    const table = document.querySelector(".walk-before-after")!;
    const box = getComputedStyle(table.parentElement!);
    expect(table.parentElement).toHaveClass("walk-table-box");
    expect(box.overflowX).toBe("auto");
    for (const cell of table.querySelectorAll("th, td")) expect(getComputedStyle(cell).getPropertyValue("overflow-wrap"), cell.textContent!).toBe("break-word");
    for (const header of table.querySelectorAll("thead th")) expect(getComputedStyle(header).whiteSpace).toBe("nowrap");
    for (const code of table.querySelectorAll(".walk-code")) expect(getComputedStyle(code).getPropertyValue("overflow-wrap")).toBe("break-word");
  }, 30_000);
});

// The folded Decide button once showed only "Decide…", smaller-looking than the header's buttons and
// read as cut off. jsdom measures nothing, so this checks the rules: the header's button class with
// no ellipsis, "Decide" kept whole, the counts free to wrap to a second line inside the button, the corner no wider than the column, and the column's end padded by the button's height.
describe("the folded Decide button", () => {
  const original = globalThis.ResizeObserver;
  let observed: Array<{ callback: () => void; element: Element }> = [];
  beforeEach(() => {
    observed = [];
    globalThis.ResizeObserver = class {
      #callback: () => void;
      constructor(callback: () => void) {
        this.#callback = callback;
      }
      observe(element: Element) {
        observed.push({ callback: this.#callback, element });
      }
      unobserve() {}
      disconnect() {}
    } as unknown as typeof ResizeObserver;
  });
  afterEach(() => {
    globalThis.ResizeObserver = original;
  });

  it("shows Decide and the counts in full, wrapping the counts rather than clipping them, and pads the column by its height", async () => {
    openReview(RETRY_RUN);
    await walkthrough();
    const button = await screen.findByRole("button", { name: "Decide 1 included · 0 left out" }, SLOW);
    expect(button).toHaveClass("pt-button");
    expect(button).not.toHaveTextContent("…");
    const style = getComputedStyle(button);
    expect(style.whiteSpace).toBe("normal");
    expect(style.flexWrap).toBe("wrap");
    expect(style.textOverflow).not.toBe("ellipsis");
    expect(style.overflow).not.toBe("hidden");
    expect(style.getPropertyValue("max-inline-size")).toBe("100%");
    expect(getComputedStyle(button.querySelector(".decide-open-label")!).whiteSpace).toBe("nowrap");
    const corner = button.closest(".decide-corner")!;
    expect(getComputedStyle(corner).flexWrap).toBe("wrap");
    expect(getComputedStyle(corner).getPropertyValue("max-inline-size")).toBe("calc(100% - var(--s-space-48))");

    const main = corner.parentElement as HTMLElement;
    Object.defineProperty(corner, "offsetHeight", { configurable: true, value: 52 });
    for (const { callback, element } of observed) if (element === corner) callback();
    expect(main.style.getPropertyValue("--decide-corner-size")).toBe("52px");
    expect(getComputedStyle(document.querySelector(".walk-column")!).getPropertyValue("padding-block-end")).toContain("var(--decide-corner-size, 0px)");
  }, 30_000);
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

  // In a narrow pane the column spans the walkthrough, so the folded Decide button floated over its
  // text and buttons, such as Capture the change, wherever the walkthrough was scrolled.
  it("leaves a strip under the walkthrough for the folded Decide button below 52rem, and none above it or once the bar opens", async () => {
    openReview(RETRY_RUN);
    await walkthrough();
    const view = document.querySelector(".walkthrough")!;
    const button = await screen.findByRole("button", { name: /^Decide/ }, SLOW);
    const corner = button.closest(".decide-corner")!;
    const main = corner.parentElement!;
    Object.defineProperty(corner, "offsetHeight", { configurable: true, value: 52 });
    for (const observed of observers) if (observed.elements.includes(corner)) observed.callback([], {} as ResizeObserver);
    const strip = () => getComputedStyle(main).getPropertyValue("padding-block-end");
    resize(view, 1000);
    expect(strip()).not.toContain("--decide-corner-size");
    resize(view, 500);
    expect(strip()).toBe("calc(var(--decide-corner-size, 0px) + var(--s-space-32))");
    // The opened bar sits under the walkthrough, not over it, so it needs no strip.
    fireEvent.click(button);
    expect(main.querySelector(".decide-corner")).toBeNull();
    expect(strip()).not.toContain("--decide-corner-size");
  }, 30_000);

  it("stacks Places to look's list above the selected place below 44rem, and puts it back beside the place above", async () => {
    openReview(RETRY_RUN);
    await walkthrough();
    const step = document.querySelector(".places-step")!;
    const list = screen.getByRole("tablist", { name: "Places to look" });
    const place = screen.getByRole("tabpanel");
    expect(step).not.toHaveAttribute("data-stacked");
    expect(getComputedStyle(step).gridTemplateColumns).toBe("minmax(13rem, 17rem) minmax(0, 1fr)");
    resize(step, 600);
    expect(step).toHaveAttribute("data-stacked");
    expect(getComputedStyle(step).gridTemplateColumns).toBe("minmax(0, 1fr)");
    expect(follows(list, place)).toBe(true);
    // Each keeps to the column's width with the place's code in it.
    await diffs();
    expectCodeFits(step);
    resize(step, 900);
    expect(step).not.toHaveAttribute("data-stacked");
    expect(getComputedStyle(step).gridTemplateColumns).toBe("minmax(13rem, 17rem) minmax(0, 1fr)");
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

  // Two columns of code side by side left each about 20 characters in a narrow pane.
  it("shows the Diff unified below 48rem until the user picks a layout, and split above it", async () => {
    openReview(RETRY_RUN);
    fireEvent.click(await screen.findByRole("button", { name: "Diff" }, SLOW));
    const files = await screen.findByRole("navigation", { name: "Changed files" }, SLOW);
    const review = files.closest(".w-review")!;
    const pressed = () => within(screen.getByRole("group", { name: "Diff layout" })).getByRole("button", { pressed: true }).textContent;
    expect(pressed()).toBe("Split");
    resize(review, 500);
    expect(pressed()).toBe("Unified");
    resize(review, 1000);
    expect(pressed()).toBe("Split");
    // A layout the user picked stays, whatever the width.
    resize(review, 500);
    fireEvent.click(screen.getByRole("button", { name: "Split" }));
    expect(pressed()).toBe("Split");
    resize(review, 1000);
    resize(review, 500);
    expect(pressed()).toBe("Split");
  }, 30_000);
});

// Section titles once matched the prose's size with nothing between sections, so they ran together.
// jsdom resolves no theme variables, so these check the rules: each title is the theme's next size up
// and semibold, and the theme's divider sits above every section but the first.
describe("the walkthrough's sections", () => {
  const divider = "var(--s-divider-width) var(--s-divider-style) var(--s-divider-color)";
  const borderTop = (element: Element) => getComputedStyle(element).getPropertyValue("border-block-start");

  it("titles each section one size above the prose, with the theme's divider above all but the first", async () => {
    openReview(RETRY_RUN);
    await walkthrough();
    const sections = [...document.querySelectorAll(".walk-column > .walk-section")];
    expect(sections.map((section) => section.querySelector("h3")!.textContent)).toEqual([
      expect.stringMatching(/^About this PR/),
      expect.stringMatching(/^Description/),
      expect.stringMatching(/^Places to look/),
      expect.stringMatching(/^Calls before and after/),
      expect.stringMatching(/^What Whooper checked and didn't/),
      expect.stringMatching(/^Files that usually change with these/),
      expect.stringMatching(/^The change, layer by layer/),
    ]);
    for (const section of sections) {
      const title = getComputedStyle(section.querySelector("h3")!);
      expect(title.fontSize, section.textContent!).toBe("var(--s-size-lg)");
      expect(title.fontWeight, section.textContent!).toBe("var(--s-weight-semibold)");
    }
    expect(borderTop(sections[0])).toBe("");
    for (const section of sections.slice(1)) {
      expect(borderTop(section), section.querySelector("h3")!.textContent!).toBe(divider);
      expect(getComputedStyle(section).getPropertyValue("padding-block-start")).toBe("var(--s-space-24)");
    }
    // The layers start under "The change, layer by layer", the last section; each open layer after
    // the first has its own divider.
    const heads = [...document.querySelectorAll(".walk-layer-head")];
    expect(heads).toHaveLength(2);
    expect(getComputedStyle(heads[0].querySelector("h3")!).fontSize).toBe("var(--s-size-lg)");
    expect(borderTop(heads[0])).toBe("");
    expect(borderTop(heads[1])).toBe(divider);
  }, 30_000);
});
