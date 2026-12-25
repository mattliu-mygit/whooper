import solid from "@solidjs/vite-plugin";
import type { Plugin, Rollup } from "vite";
import { defineConfig } from "vitest/config";

/**
 * The modules of the diff's highlighter whose chunks index.html preloads, by their path in
 * node_modules: @pierre/diffs's Shiki backend, which brings Shiki's core; the list of Shiki's
 * grammars; Oniguruma's engine and its WebAssembly, which the page asks for (configureHighlighter in
 * src/main.tsx) and Prompting Time's page policy allows ('wasm-unsafe-eval'); and the JavaScript
 * engine, which Ditto falls back to where a policy refuses WebAssembly. Each build renames their
 * chunks, so a page open across a rebuild or update could no longer load them later and would draw
 * empty diffs (see src/highlighter.ts). By path, not chunk name, since a grammar's chunk may take the
 * same name, such as WebAssembly's text format's "wasm". The build fails if one is missing, as when a
 * new @pierre/diffs or Shiki moves them.
 */
export const HIGHLIGHTER_MODULES = [
  "node_modules/@pierre/diffs/dist/highlighter/backends/shiki.js",
  "node_modules/shiki/dist/langs.mjs",
  "node_modules/shiki/dist/engine-oniguruma.mjs",
  "node_modules/shiki/dist/wasm.mjs",
  "node_modules/shiki/dist/engine-javascript.mjs",
];

/** The chunk of each of `modules`, which it is the entry of. */
export function chunksOf(bundle: Rollup.OutputBundle, modules: readonly string[]): Rollup.OutputChunk[] {
  const chunks = Object.values(bundle).filter((output): output is Rollup.OutputChunk => output.type === "chunk");
  return modules.map((module) => {
    const chunk = chunks.find((candidate) => candidate.facadeModuleId?.endsWith(`/${module}`));
    if (!chunk) throw new Error(`The build has no chunk of ${module}, of the diff's highlighter, to preload; see HIGHLIGHTER_MODULES in vite.config.ts.`);
    return chunk;
  });
}

/** The files of the highlighter's chunks and the chunks they import, except the page's entry. */
function highlighterFiles(bundle: Rollup.OutputBundle): string[] {
  const byFile = new Map(Object.values(bundle).flatMap((output) => (output.type === "chunk" ? [[output.fileName, output] as const] : [])));
  const files = new Set<string>();
  const add = (chunk: Rollup.OutputChunk) => {
    if (chunk.isEntry || files.has(chunk.fileName)) return;
    files.add(chunk.fileName);
    for (const imported of chunk.imports) add(byFile.get(imported)!);
  };
  for (const chunk of chunksOf(bundle, HIGHLIGHTER_MODULES)) add(chunk);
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
