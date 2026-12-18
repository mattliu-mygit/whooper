import { createSignal, onSettled } from "solid-js";

/**
 * Whether a view is too narrow for its list or navigator beside a readable column, as when the Ask
 * panel opens in a small window, so the list folds to its labeled rail rather than squeezing the
 * column until its comments clip. `opened` is whether the user unfolded the list while it was
 * narrow, which keeps it open until the view widens again. `observe` takes the view's element.
 */
export function createNarrowFold(minRem: number) {
  const [narrow, setNarrow] = createSignal(false);
  const [opened, setOpened] = createSignal(false);
  let box: HTMLElement | undefined;
  let observer: ResizeObserver | undefined;
  onSettled(() => {
    observer = new ResizeObserver((entries) => {
      const width = entries[entries.length - 1]?.contentRect.width ?? 0;
      // A hidden view, such as the walkthrough while a view shows in full, measures 0; keep its fold.
      if (width === 0) return;
      const now = width < minRem * (parseFloat(getComputedStyle(document.documentElement).fontSize) || 16);
      setNarrow(now);
      if (!now) setOpened(false);
    });
    // A view shown later, as the page's frame once Prompting Time opens a route, is observed once its ref runs.
    if (box) observer.observe(box);
    return () => observer?.disconnect();
  });
  return {
    /** Whether to show the rail in place of the list, before any fold the user chose. */
    folded: () => narrow() && !opened(),
    narrow,
    /** The user unfolded the list; kept only while narrow. */
    open: () => {
      if (narrow()) setOpened(true);
    },
    /** The user folded the list again. */
    close: () => setOpened(false),
    observe: (element: HTMLElement) => {
      if (box && box !== element) observer?.unobserve(box);
      box = element;
      observer?.observe(element);
    },
  };
}
