import solid from "@solidjs/vite-plugin";
import type { Plugin, Rollup } from "vite";
import { defineConfig } from "vitest/config";

/**
 * The chunks of the diff's highlighter that index.html preloads, by the name Rolldown gives each
 * for its module in @pierre/diffs or Shiki: Shiki, which brings its core, the list of its grammars,
 * and the JavaScript regex engine, which Pierre uses because Prompting Time's page policy blocks
 * WebAssembly. Each build renames them, so a page open across a rebuild or update could no longer load them later
 * and would draw empty diffs (see src/highlighter.ts). The build fails if one is missing, as when a
 * new @pierre/diffs or Shiki renames them.
 */
export const HIGHLIGHTER_CHUNKS = ["shiki", "langs", "engine-javascript"];

/** The files of the highlighter's chunks and the chunks they import, except the page's entry. */
function highlighterFiles(bundle: Rollup.OutputBundle): string[] {
  const chunks = Object.values(bundle).filter((output): output is Rollup.OutputChunk => output.type === "chunk");
  const byFile = new Map(chunks.map((chunk) => [chunk.fileName, chunk]));
  const files = new Set<string>();
  const add = (chunk: Rollup.OutputChunk) => {
    if (chunk.isEntry || files.has(chunk.fileName)) return;
    files.add(chunk.fileName);
    for (const imported of chunk.imports) add(byFile.get(imported)!);
  };
  for (const name of HIGHLIGHTER_CHUNKS) {
    // Rolldown names a chunk for its module: shiki for @pierre/diffs's Shiki backend, langs and
    // engine-javascript for Shiki's files of those names.
    const chunk = chunks.find((candidate) => candidate.name === name);
    if (!chunk) throw new Error(`The build has no ${name} chunk of the diff's highlighter to preload; see HIGHLIGHTER_CHUNKS in vite.config.ts.`);
    add(chunk);
  }
  return [...files].sort();
}

const preloadHighlighter: Plugin = {
  name: "whooper-preload-highlighter",
  apply: "build",
  transformIndexHtml: {
    order: "post",
    handler: (_html, { bundle }) =>
      highlighterFiles(bundle!).map((file) => ({
        tag: "link",
        attrs: { rel: "modulepreload", crossorigin: true, href: `./${file}`, "data-highlighter": true },
        injectTo: "head" as const,
      })),
  },
};

// Prompting Time shows the page in an iframe sandboxed to scripts only, which gives it the opaque
// origin "null", so even its own module scripts load as cross-origin requests. The dev server and
// preview allow that origin; dev/index.html is that iframe with the fake host.
const sandboxed = { origin: "null" };

export default defineConfig({
  plugins: [solid(), preloadHighlighter],
  // Relative asset paths, so the built page works wherever Prompting Time serves page/dist from.
  base: "./",
  server: { host: "localhost", port: 5175, strictPort: true, cors: sandboxed },
  preview: { host: "localhost", port: 5175, strictPort: true, cors: sandboxed },
  test: {
    environment: "jsdom",
    setupFiles: ["./src/test/setup.ts"],
    // The page's own CSS reaches a test as text (`?raw`), for the layout checks in src/test/layout.ts,
    // and solid-ditto's theme, which defines the custom properties it uses, for src/cssVars.test.ts.
    css: { include: [/src\/app\.css/, /src\/review\/review\.css/, /solid-ditto\/src\/theme\/sigil\.css/] },
  },
});
