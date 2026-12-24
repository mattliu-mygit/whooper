import { createSignal } from "solid-js";
import { readStorage, writeStorage } from "solid-ditto";

/** The Ask panel's widths in CSS pixels: its narrowest, the one it opens at, and the step of one
 * arrow key on its resize handle; at its widest it takes this share of the window. */
export const ASK_WIDTH = { min: 320, initial: 420, step: 16, maxShare: 0.7 } as const;

const KEY = "whooper.ask-width";

/** The width the panel shows for a chosen `width` in a window `windowWidth` wide: no narrower than
 * the minimum, no wider than 70% of the window, and the minimum in a window too narrow for both. */
export function fitAskWidth(width: number, windowWidth: number): number {
  // The epsilon keeps 1440 × 0.7, 1007.999… in floating point, at 1008.
  const max = Math.max(ASK_WIDTH.min, Math.floor(windowWidth * ASK_WIDTH.maxShare + 1e-6));
  return Math.round(Math.min(Math.max(width, ASK_WIDTH.min), max));
}

export type AskWidth = ReturnType<typeof createAskWidth>;

/**
 * The Ask panel's width the user chose, kept in localStorage where the page has it and otherwise in
 * memory. Prompting Time sandboxes the page to scripts only, which gives it an opaque origin, where
 * reading localStorage throws (readStorage then reads null), so in Prompting Time the width lasts
 * until the page reloads, as the rest of the page's memory does (see memory.ts).
 */
export function createAskWidth() {
  let kept: number | null = null;
  const stored = (): number | null => {
    const value = Number(readStorage(KEY) ?? NaN);
    return Number.isFinite(value) && value > 0 ? value : null;
  };
  const [width, setWidth] = createSignal(stored() ?? ASK_WIDTH.initial);
  return {
    /** The width the user chose, before it is fit to the window. */
    width,
    /** Shows `value` while a drag moves, without keeping it. */
    preview: (value: number) => setWidth(Math.round(value)),
    /** Shows and keeps `value`. */
    save(value: number) {
      kept = Math.round(value);
      setWidth(kept);
      writeStorage(KEY, String(kept));
    },
    /** The width kept last: localStorage's, or memory's where the page has no localStorage. */
    kept: () => stored() ?? kept,
  };
}

/** The one width every review's Ask panel shares while the page stays loaded. */
export const askWidth = createAskWidth();
