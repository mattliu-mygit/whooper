// @vitest-environment node
import { build, type Rollup } from "vite";
import { describe, expect, it } from "vitest";
import { HIGHLIGHTER_CHUNKS } from "../vite.config";

describe("the built page", () => {
  it("preloads the diff's highlighter with index.html, so a rebuild while the page is open can't leave its diffs empty", async () => {
    const { output } = (await build({
      configFile: new URL("../vite.config.ts", import.meta.url).pathname,
      logLevel: "silent",
      build: { write: false },
    })) as Rollup.RollupOutput;
    const html = output.find((file) => file.fileName === "index.html") as Rollup.OutputAsset;
    const preloaded = [...String(html.source).matchAll(/<link rel="modulepreload" crossorigin href="\.\/([^"]+)" data-highlighter>/g)].map((match) => match[1]);
    for (const name of HIGHLIGHTER_CHUNKS) expect(preloaded.some((file) => file.startsWith(`assets/${name}-`))).toBe(true);
    // Shiki's core comes with it, as a chunk Shiki imports.
    expect(preloaded.some((file) => file.startsWith("assets/core-"))).toBe(true);
    const files = output.map((file) => file.fileName);
    for (const file of preloaded) expect(files).toContain(file);
  }, 60_000);
});
