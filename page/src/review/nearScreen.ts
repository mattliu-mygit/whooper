import { createSignal, onCleanup } from "solid-js";

/** How far beyond the edges of the scroller a part starts to draw, so it is drawn before it scrolls
 * into view: about two screens of code. */
export const NEAR_SCREEN_PX = 1600;

/**
 * Parts of a long scroller, such as a walkthrough's layer files, that draw only once they come near
 * the screen, and then stay drawn. Drawing every layer file of a 200-file review at once, each a Diff
 * with its code coloured, froze WebKit for 11 to 19 s. A part not drawn yet shows a placeholder of
 * about its height, which `observe` watches; `draw` draws parts at once, as for a jump to one or a
 * match of the find bar in one. Without IntersectionObserver, as in jsdom, every part draws at once.
 */
export function createNearScreen(root: () => Element | undefined) {
  const [drawn, setDrawn] = createSignal<ReadonlySet<string>>(new Set());
  const draw = (...keys: string[]) => {
    if (keys.every((key) => drawn().has(key))) return;
    setDrawn((now) => new Set([...now, ...keys]));
  };
  let observer: IntersectionObserver | null = null;
  const watched = new Map<Element, string>();
  onCleanup(() => observer?.disconnect());
  return {
    /** Whether the part `key` is drawn. */
    isDrawn: (key: string) => drawn().has(key),
    draw,
    /** Watches the placeholder of part `key`, which draws once it comes within NEAR_SCREEN_PX of the
     * scroller's view; the returned function stops watching it. */
    observe(element: Element, key: string): () => void {
      if (typeof IntersectionObserver === "undefined") {
        queueMicrotask(() => draw(key));
        return () => {};
      }
      observer ??= new IntersectionObserver(
        (entries) => {
          const near = entries.flatMap((entry) => (entry.isIntersecting ? [watched.get(entry.target)] : [])).filter((found): found is string => found !== undefined);
          if (near.length > 0) draw(...near);
        },
        { root: root() ?? null, rootMargin: `${NEAR_SCREEN_PX}px 0px` },
      );
      watched.set(element, key);
      observer.observe(element);
      return () => {
        watched.delete(element);
        observer?.unobserve(element);
      };
    },
  };
}

/** About how tall a Diff of `lines` lines draws, in px, for a placeholder that keeps the scroll
 * position close while the parts above it draw: a 20px row each, and the file's bar. */
export const estimatedHeight = (lines: number) => 40 + lines * 20;
