import { describe, expect, it } from "vitest";

// The page's style sheets; solid-ditto's theme, which defines the custom properties they share (the
// tests read only it of solid-ditto's sheets, test.css in vite.config.ts); and the page's code, which
// sets some on elements' styles.
const read = (files: Record<string, string>) => Object.values(files);
const page = read(import.meta.glob<string>("./**/*.css", { query: "?raw", import: "default", eager: true }));
const ditto = read(import.meta.glob<string>("/node_modules/solid-ditto/src/theme/sigil.css", { query: "?raw", import: "default", eager: true }));
const code = read(import.meta.glob<string>(["./**/*.{ts,tsx}", "!./**/*.test.{ts,tsx}"], { query: "?raw", import: "default", eager: true }));

describe("the page's style sheets", () => {
  it("use only custom properties something defines, since an undefined one drops its whole declaration", () => {
    const defined = new Set([...[...page, ...ditto].join("\n").matchAll(/(--[\w-]+)\s*:/g), ...code.join("\n").matchAll(/["'](--[\w-]+)["']/g)].map((m) => m[1]));
    // var(--name) with no fallback, which an undefined name leaves invalid.
    const used = page.flatMap((sheet) => [...sheet.matchAll(/var\((--[\w-]+)\s*\)/g)].map((m) => m[1]));
    expect(ditto.join("\n")).toMatch(/--s-space-8\s*:/);
    expect([...new Set(used.filter((name) => !defined.has(name)))]).toEqual([]);
  });
});
