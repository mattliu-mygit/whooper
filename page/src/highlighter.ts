import { createSignal } from "solid-js";
import { warmHighlighter } from "solid-ditto";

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

/**
 * Loads the highlighter while the page is idle (Ditto's warmHighlighter), with the grammars of the
 * files `paths` names, so the diffs drawn next wait for neither: the list warms Shiki alone, so the
 * first review opened loads only its languages' grammars, and a review warms its files' grammars as
 * it opens. Not in the tests, where it would only add work.
 */
export function warm(paths: readonly string[] = []) {
  if (import.meta.env.MODE === "test") return;
  void warmHighlighter({ paths }).catch(() => {});
}
