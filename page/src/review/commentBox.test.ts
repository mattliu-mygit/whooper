import { describe, expect, it } from "vitest";
import { usePageCss } from "../test/layout";
import { placeCommentBox } from "./commentBox";

const VIEW = { width: 1440, height: 900 };
const SIZE = { width: 352, height: 200 };
const rect = (top: number, bottom: number, left = 300, right = 1300) => ({ top, bottom, left, right });

describe("where the Comment box goes", () => {
  it("goes under the selected line when nothing is there", () => {
    expect(placeCommentBox(rect(300, 320, 400, 600), [], SIZE, VIEW)).toEqual({ top: 326, left: 400 });
  });

  it("goes under the line's draft cards rather than over them", () => {
    // Two cards stacked under the line: the box goes under the second, where the new card will show.
    expect(placeCommentBox(rect(300, 320), [rect(320, 400), rect(406, 480)], SIZE, VIEW).top).toBe(486);
  });

  it("goes above the line when the spot under its cards runs past the window", () => {
    expect(placeCommentBox(rect(600, 620), [rect(620, 800)], SIZE, VIEW).top).toBe(394);
  });

  it("stays in the window under the line, over a card, when no spot is clear", () => {
    const placed = placeCommentBox(rect(300, 320), [rect(80, 296), rect(320, 890)], SIZE, VIEW);
    expect(placed.top).toBe(326);
  });

  it("keeps the box inside the window's sides", () => {
    expect(placeCommentBox(rect(300, 320, 1300, 1400), [], SIZE, VIEW).left).toBe(VIEW.width - SIZE.width - 8);
    expect(placeCommentBox(rect(300, 320, -40, 100), [], SIZE, VIEW).left).toBe(8);
  });

  it("is opaque and raised above the review and the selection bar, so a card it covers can't show through", () => {
    const remove = usePageCss();
    const box = document.createElement("div");
    box.className = "ask-comment";
    const bar = document.createElement("div");
    bar.className = "ask-bar";
    document.body.append(box, bar);
    const style = getComputedStyle(box);
    expect(style.position).toBe("fixed");
    expect(Number(style.zIndex)).toBeGreaterThan(Number(getComputedStyle(bar).zIndex));
    expect(style.isolation).toBe("isolate");
    // The theme's elevated surface over Canvas, the browser's opaque page color, which jsdom resolves to white.
    expect(style.backgroundImage).toContain("linear-gradient(var(--s-surface-elevated), var(--s-surface-elevated))");
    expect(style.backgroundColor).toBe("rgb(255, 255, 255)");
    expect(style.boxShadow).toBe("var(--s-shadow-xl)");
    box.remove();
    bar.remove();
    remove();
  });
});
