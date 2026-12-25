import { createSignal } from "solid-js";
import { highlightCode } from "solid-ditto";

/**
 * Pierre loads the diff's highlighter, Shiki, and each language's grammar from chunks the page
 * imports when it first needs them, and a build renames most of them. Prompting Time serves
 * page/dist as it is on disk, so after Whooper is rebuilt or updated an open page asks for names
 * that are gone, and Pierre draws an empty diff without throwing. So the build preloads Shiki's
 * chunks with the page (see vite.config.ts), and the page notes when a chunk it needs is gone: a
 * preloaded chunk that didn't load, which importing it again shows, or a grammar, which Vite's
 * loader reports with a vite:preloadError event. Grammars that import nothing, such as Go's, keep
 * their names across builds.
 */
const STALE = "Whooper's page changed on disk since it opened, so the diff's highlighter couldn't load";
const [problem, setProblem] = createSignal<string | null>(null);
window.addEventListener("vite:preloadError", () => setProblem(STALE));
let checked = false;

/** Why diffs can't be drawn in this page, or null. The first call checks the preloaded chunks. */
export function highlighterProblem(): string | null {
  if (!checked) {
    checked = true;
    const chunks = [...document.querySelectorAll<HTMLLinkElement>("link[rel=modulepreload][data-highlighter]")];
    Promise.all(chunks.map((link) => import(/* @vite-ignore */ link.href))).catch(() => setProblem(STALE));
  }
  return problem();
}

let warmed = false;
/**
 * Loads the highlighter while the page is idle, as while the lists show, so the first review the user
 * opens loads only its languages' grammars: Pierre's diffs and highlightCode share one highlighter, so
 * colouring a word as plain text loads Shiki, its theme, and its regex engine for both. A grammar is
 * left to the review that needs it: warming TypeScript's froze the list in WebKit for 650 ms, about
 * what it saves a TypeScript review's first open, and nothing for a Go one. Once a page; not in the
 * tests, where it would only add work. WebKit has no requestIdleCallback, so it waits a second there.
 */
export function warmHighlighter() {
  if (warmed || import.meta.env.MODE === "test") return;
  warmed = true;
  const warm = () => void highlightCode("x", "text").catch(() => {});
  if ("requestIdleCallback" in window) window.requestIdleCallback(warm, { timeout: 5000 });
  else setTimeout(warm, 1000);
}
