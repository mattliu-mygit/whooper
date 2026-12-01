import type { Rect } from "./selection";

/** The space the Comment box keeps from the selected line and the cards it sits beside, and from the window's edges. */
const GAP = 6;
const EDGE = 8;

/**
 * Where the Comment box goes, as the window coordinates of its top-left corner: under the selected
 * line, or under the draft cards drawn below it, at the first spot that covers no card, where the
 * new card will show; when that spot runs past the window's bottom, above the line. With the line at
 * 300 to 320 and its card at 320 to 400, a box 200 tall goes at 406, under the card. When neither spot
 * fits, as with the line scrolled out of the window or cards above and below it, the box goes under
 * the line, kept in the window, and its opaque background hides what it covers (review.css).
 */
export function placeCommentBox(line: Rect, cards: readonly Rect[], size: { width: number; height: number }, view: { width: number; height: number }) {
  const left = Math.max(EDGE, Math.min(line.left, view.width - size.width - EDGE));
  const fits = (top: number) => top >= EDGE && top + size.height <= view.height - EDGE;
  const covers = (top: number) =>
    cards.some((card) => card.top < top + size.height && card.bottom > top && card.left < left + size.width && card.right > left);
  const below = [line.bottom, ...cards.filter((card) => card.top >= line.bottom - 1).map((card) => card.bottom)]
    .sort((a, b) => a - b)
    .map((y) => y + GAP)
    .find((top) => !covers(top));
  const above = line.top - GAP - size.height;
  const top =
    below !== undefined && fits(below)
      ? below
      : fits(above) && !covers(above)
        ? above
        : Math.max(EDGE, Math.min(line.bottom + GAP, view.height - size.height - EDGE));
  return { top, left };
}
