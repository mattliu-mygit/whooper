import { screen, waitFor, within } from "@testing-library/dom";
import { parsePatchFiles } from "@prompting-time/ui";
import { afterEach, describe, expect, it, vi } from "vitest";
import { REGIONS_PATCH } from "./fixtures";
import { scanFile } from "./regions";
import { fireEvent, openReview, SLOW } from "./test/review";

// Regions of code in the Diff: the outline above a file, folded imports and types, and the
// functions the file names most, from the highlighter's scopes.

const RUN = "20310727T010246Z-101";
const TS = "web/src/evaluations/EvaluationStudioProject.ts";
const GO = "internal/evaluations/handler.go";
const fileOf = (path: string) => parsePatchFiles(REGIONS_PATCH).flatMap((patch) => patch.files).find((file) => file.name === path)!;
const card = (path: string) => document.querySelector<HTMLElement>(`article[data-path="${path}"]`)!;
const shadowOf = (path: string) => card(path).querySelector("diffs-container")!.shadowRoot!;
const cssOf = (path: string) => [...shadowOf(path).querySelectorAll("style")].map((style) => style.textContent).join("\n");
const bar = (path: string) => within(card(path)).getByRole("group", { name: `Outline of ${path.split("/").at(-1)}` });
const chips = (path: string) => [...bar(path).querySelectorAll(".w-regions-chip")].map((chip) => chip.textContent);
/** A click as Pierre hears it, which needs the pointer's down and up first. */
const click = (element: Element) => {
  element.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, composed: true, button: 0 }));
  element.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, composed: true, button: 0 }));
  fireEvent.click(element);
};

/** Opens the regions review on its Diff and shows file `path`, once its outline is drawn. */
async function openFile(path: string) {
  openReview(RUN, { diff: REGIONS_PATCH });
  fireEvent.click(await screen.findByRole("button", { name: new RegExp(path.split("/").at(-1)!.replace(".", "\\.")) }, SLOW));
  await waitFor(() => expect(card(path).querySelector(".w-regions")).not.toBeNull(), SLOW);
  await waitFor(() => expect(shadowOf(path).querySelector("[data-line]")).not.toBeNull(), SLOW);
}

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("regions of code", () => {
  it("finds a TypeScript file's imports, types, constants, and functions, and where its functions are named", async () => {
    const scan = (await scanFile(fileOf(TS), TS))!;
    expect(scan.regions.slice(0, 8).map((region) => [region.kind, region.label, region.start, region.end])).toEqual([
      ["imports", "Imports", 1, 7],
      ["constants", "Constants", 9, 10],
      ["types", "Types", 12, 24],
      ["constants", "EMPTY_FILTERS", 26, 26],
      // The comment above a function belongs to it.
      ["functions", "storageKey", 28, 31],
      ["functions", "readStoredFilters", 33, 44],
      ["functions", "writeStoredFilters", 46, 48],
      ["functions", "clearStoredFilters", 50, 52],
    ]);
    const storageKey = scan.helpers.find((helper) => helper.name === "storageKey")!;
    expect(storageKey.definition).toEqual({ line: 29, old: false, start: 9, end: 19 });
    // Its uses outside its definition; the template literal in its body names none.
    expect(storageKey.uses.map((use) => use.line)).toEqual([34, 47, 51, 142]);
  });

  it("finds a changed Go file's regions, a function a hunk starts inside by git's header, and a use on a removed line", async () => {
    const scan = (await scanFile(fileOf(GO), GO))!;
    expect(scan.regions.map((region) => [region.kind, region.label, region.start, region.end, region.added, region.removed])).toEqual([
      ["imports", "Imports", 3, 11, 2, 0],
      // The hunk "@@ -34,22 +36,32 @@ func writeError(" starts inside writeError.
      ["functions", "writeError", 36, 37, 0, 0],
      ["constants", "maxLimit", 39, 39, 1, 0],
      ["functions", "parseLimit", 41, 51, 5, 1],
      ["functions", "Handler.List", 53, 67, expect.any(Number), expect.any(Number)],
      ["functions", "Handler.Get", 80, 81, 0, 0],
      ["functions", "Handler.PassRates", 83, 96, expect.any(Number), 0],
      ["functions", "parseKs", 98, 108, expect.any(Number), 0],
      ["functions", "Handler.Delete", 110, 112, 0, 0],
    ]);
    // Methods aren't helpers: a name such as Get matches other types' methods.
    expect(scan.helpers.map((helper) => helper.name)).toEqual(["writeError", "parseLimit", "parseKs"]);
    const writeError = scan.helpers[0];
    expect(writeError.definition).toBeNull();
    expect(writeError.uses.filter((use) => use.old).map((use) => use.line)).toEqual([49]);
  });

  it("finds Go tests, and nothing in a file of another language", async () => {
    const path = "internal/evaluations/passrate_test.go";
    const scan = (await scanFile(fileOf(path), path))!;
    expect(scan.regions.filter((region) => region.kind === "tests").map((region) => region.label)).toEqual(["Test TestPassedWithin", "Test TestComputePassRate", "Test TestComputePassRateRejectsBigK"]);
    expect(await scanFile(fileOf(TS), "notes/readme.md")).toBeNull();
  });

  it("folds a new file's imports and long types to their first line, with a thin line above each region, and never a changed file's changed imports", async () => {
    await openFile(TS);
    expect(chips(TS).slice(0, 4)).toEqual(["Imports · folded", "Constants · 2", "Types · 4 · folded", "EMPTY_FILTERS"]);
    const css = cssOf(TS);
    expect(css).toContain('content:"  ▸ 6 more lines · Imports"');
    expect(css).toContain('content:"  ▸ 12 more lines · 4 types"');
    expect(css).toMatch(/\[data-line-index="1,1"\][^{]*\{display:none\}/);
    expect(css).toContain("border-top:1px solid var(--s-border-muted)");
    // The 11 short functions wait behind one button.
    expect(chips(TS)).toContain("11 short functions");
    expect(chips(TS)).not.toContain("storageKey 4");
    fireEvent.click(within(bar(TS)).getByRole("button", { name: "11 short functions" }));
    expect(chips(TS)).toContain("storageKey 4");

    fireEvent.click(await screen.findByRole("button", { name: /handler\.go/ }));
    await waitFor(() => expect(card(GO).querySelector(".w-regions")).not.toBeNull(), SLOW);
    await waitFor(() => expect(chips(GO)[0]).toBe("Imports · +2"), SLOW);
    await waitFor(() => expect(shadowOf(GO).querySelector("[data-line]")).not.toBeNull(), SLOW);
    expect(cssOf(GO)).not.toContain("display:none");
  }, 30_000);

  it("keeps a region open that holds a draft comment's line, with the comment under it", async () => {
    const draft = { id: "r1", path: TS, line: 3, side: "RIGHT" as const, in_diff: true, title: "Unused import", draft: "**nit:** `useCesScopeRef` is never called.", kind: "nit" as const };
    openReview(RUN, { diff: REGIONS_PATCH, findings: { status: "reviewed", skip_reason: "", approval: { verdict: "approve_once_ci_passes", reason: "ran the tests" }, findings: [draft] } as never });
    fireEvent.click(await screen.findByRole("button", { name: /EvaluationStudioProject\.ts/ }, SLOW));
    await waitFor(() => expect(card(TS).querySelector(".w-regions")).not.toBeNull(), SLOW);
    await waitFor(() => expect(chips(TS)[0]).toBe("Imports"), SLOW);
    expect(chips(TS)[2]).toBe("Types · 4 · folded");
    expect(await within(card(TS)).findByText("useCesScopeRef", { exact: false }, SLOW)).toBeInTheDocument();
  }, 30_000);

  it("unfolds a fold with a click on its first line or on its name in the outline, and folds it again from its first line", async () => {
    await openFile(TS);
    click(shadowOf(TS).querySelector('[data-line="1"]')!);
    await waitFor(() => expect(cssOf(TS)).toContain('content:"  ▾ Fold"'));
    expect(chips(TS)[0]).toBe("Imports");
    click(shadowOf(TS).querySelector('[data-line="1"]')!);
    await waitFor(() => expect(chips(TS)[0]).toBe("Imports · folded"));

    fireEvent.click(within(bar(TS)).getByRole("button", { name: "Types · 4 · folded" }));
    await waitFor(() => expect(chips(TS)[2]).toBe("Types · 4"));
    expect(cssOf(TS)).not.toContain("4 types");
  }, 30_000);

  it("colors the three functions the file names most, with their names beside the colors, and underlines each name", async () => {
    const highlights = new Map<string, Range[]>();
    vi.stubGlobal("Highlight", class {
      ranges: Range[];
      constructor(...ranges: Range[]) {
        this.ranges = ranges;
      }
    });
    vi.stubGlobal("CSS", { highlights: { set: (name: string, value: { ranges: Range[] }) => highlights.set(name, value.ranges), delete: (name: string) => highlights.delete(name) } });
    await openFile(TS);
    const named = within(bar(TS)).getAllByRole("button", { pressed: false }).filter((button) => button.querySelector(".w-regions-swatch"));
    expect(named.map((button) => button.textContent)).toEqual(["storageKey · 4 uses", "scopeFromSlug · 3 uses", "projectIdFor · 3 uses"]);
    expect(named.map((button) => button.querySelector<HTMLElement>(".w-regions-swatch")!.style.background)).toEqual(["var(--w-helper-1)", "var(--w-helper-2)", "var(--w-helper-3)"]);
    // The definition's lines and each use's line number take the color; the names are underlined in it.
    const css = cssOf(TS);
    expect(css).toContain('[data-column-number="47"]');
    expect(css).toContain("box-shadow:inset -3px 0 0 var(--w-helper-1)");
    expect(css).toContain("::highlight(whooper-helper-1){text-decoration:underline 2px var(--w-helper-1)");
    await waitFor(() => expect(highlights.get("whooper-helper-1")?.map(String)).toEqual(Array(5).fill("storageKey")));
  }, 30_000);

  it("picks a function with a click on its name in the code, lists where it is named with links, and Esc clears it", async () => {
    await openFile(TS);
    const name = [...shadowOf(TS).querySelectorAll('[data-line="47"] [data-char]')].find((token) => token.textContent === "storageKey")!;
    click(name);
    const status = await within(bar(TS)).findByRole("status");
    expect(status.textContent).toMatch(/^storageKey defined at 29 · used at /);
    expect([...status.querySelectorAll("button")].map((button) => button.textContent)).toEqual(["29", "34", "47", "51", "142", "Clear (Esc)"]);
    expect(cssOf(TS)).toContain("::highlight(whooper-helper-picked)");
    expect(within(bar(TS)).getByRole("button", { name: "storageKey · 4 uses" })).toHaveAttribute("aria-pressed", "true");

    // A link scrolls to its line: the Diff's target, which highlights it.
    fireEvent.click(within(status).getByRole("button", { name: "142" }));
    await waitFor(() => expect(cssOf(TS)).toContain('[data-line="142"]'));

    fireEvent.keyDown(document.body, { key: "Escape" });
    expect(within(bar(TS)).queryByRole("status")).toBeNull();
    expect(cssOf(TS)).not.toContain("whooper-helper-picked");
  }, 30_000);

  it("lets ⌘F find a line in a folded region, and unfolds the region to show it", async () => {
    await openFile(TS);
    fireEvent.keyDown(document.body, { key: "f", metaKey: true });
    const find = screen.getByRole("search", { name: "Find in this review" });
    fireEvent.input(within(find).getByRole("textbox"), { target: { value: "ces/scope" } });
    // Once, though the folded line is in the diff's rows too: the find bar skips the rows a fold hides.
    await waitFor(() => expect(within(find).getByRole("status").textContent).toBe("1 of 1"));
    await waitFor(() => expect(chips(TS)[0]).toBe("Imports"));
    expect(cssOf(TS)).not.toContain("6 more lines");
  }, 30_000);
});
