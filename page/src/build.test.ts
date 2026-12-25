// @vitest-environment node
import { build, type Rollup } from "vite";
import { describe, expect, it } from "vitest";
import { chunksOf, HIGHLIGHTER_MODULES } from "../vite.config";

describe("the built page", () => {
  it("preloads the diff's highlighter with index.html, so a rebuild while the page is open can't leave its diffs empty", async () => {
    const { output } = (await build({
      configFile: new URL("../vite.config.ts", import.meta.url).pathname,
      logLevel: "silent",
      build: { write: false },
    })) as Rollup.RollupOutput;
    const html = output.find((file) => file.fileName === "index.html") as Rollup.OutputAsset;
    const preloaded = [...String(html.source).matchAll(/<link rel="modulepreload" crossorigin href="\.\/([^"]+)" data-highlighter>/g)].map((match) => match[1]);
    const bundle = Object.fromEntries(output.map((file) => [file.fileName, file]));
    for (const chunk of chunksOf(bundle, HIGHLIGHTER_MODULES)) expect(preloaded).toContain(chunk.fileName);
    // Oniguruma's WebAssembly, not the grammar of WebAssembly's text format, which shares its name.
    expect(preloaded.filter((file) => file.startsWith("assets/wasm-"))).toHaveLength(1);
    // Shiki's core comes with it, as a chunk Shiki imports.
    expect(preloaded.some((file) => file.startsWith("assets/core-"))).toBe(true);
    const files = output.map((file) => file.fileName);
    for (const file of preloaded) expect(files).toContain(file);
  }, 60_000);
});
