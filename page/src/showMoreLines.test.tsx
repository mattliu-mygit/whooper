import { screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { describe, expect, it } from "vitest";
import { HUNKS_PATCH, NAME_RUN } from "./fixtures";
import { fireEvent, openReview, SLOW, walkthrough } from "./test/review";

// Show more lines: bars above, between, and below the code that show 20 more lines of the head file,
// or every hidden one, read with whooper show --file.

const RUN = "20310727T010246Z-101";
const PATH = "internal/cacheconfig/config_test.go";
/** The text of every line the diffs inside root drew. */
const drawnText = (root: ParentNode = document) =>
  [...root.querySelectorAll("diffs-container")].map((host) => host.shadowRoot?.textContent ?? "").join("\n");
const bars = (root: ParentNode = document) => [...root.querySelectorAll<HTMLElement>(".more-lines")];
const barTexts = (root: ParentNode = document) => bars(root).map((bar) => [...bar.querySelectorAll("button")].map((button) => button.textContent).join(" | "));
const button = (name: string, root: HTMLElement = document.body) => within(root).getByRole("button", { name });
/** Lets a read's reply land and the diff draw again. */
const settle = async () => {
  for (let i = 0; i < 5; i++) {
    flush();
    await new Promise((resolve) => setTimeout(resolve, 20));
  }
};
const fileCalls = (host: ReturnType<typeof openReview>) => host.calls("show-review").filter((args) => args.includes("--file"));

describe("Show more lines", () => {
  it("in the Diff, shows bars above, between, and below the hunks, and each reads only the head lines it lacks", async () => {
    const host = openReview(RUN, { diff: HUNKS_PATCH });
    await waitFor(() => expect(drawnText()).toContain("want string"), SLOW);
    expect(barTexts()).toEqual(["Show all 14 lines above", "Show 20 hidden lines", "↑ Show 20 more lines | Show 41 hidden lines", "↓ Show 20 more lines"]);
    // Plain buttons, which Tab reaches and Enter clicks; no hover opens them.
    expect(bars().flatMap((bar) => [...bar.querySelectorAll("button")]).every((found) => found.type === "button" && !found.disabled)).toBe(true);

    fireEvent.click(button("Show 20 hidden lines"));
    await waitFor(() => expect(drawnText()).toContain("// line 22 of config_test.go, unchanged"), SLOW);
    expect(fileCalls(host)).toEqual([[RUN, "--file", PATH, "--side", "head", "--lines", "22-41"]]);
    expect(drawnText()).toContain("// line 41 of config_test.go, unchanged");
    expect(barTexts()).toEqual(["Show all 14 lines above", "↑ Show 20 more lines | Show 41 hidden lines", "↓ Show 20 more lines"]);
    // The bar clicked went, so the focus is on the file's card, not lost.
    await waitFor(() => expect(document.activeElement).toBe(document.querySelector(`article[data-path="${PATH}"]`)));

    // ↑ shows the 20 lines above the next hunk; the bar stays, with the focus on its button.
    const up = button("↑ Show 20 more lines");
    up.focus();
    fireEvent.click(up);
    await waitFor(() => expect(drawnText()).toContain("// line 69 of config_test.go, unchanged"), SLOW);
    expect(fileCalls(host).at(-1)).toEqual([RUN, "--file", PATH, "--side", "head", "--lines", "69-88"]);
    expect(drawnText()).not.toContain("// line 68 of config_test.go, unchanged");
    expect(barTexts()).toContain("↑ Show 20 more lines | Show 21 hidden lines");
    await waitFor(() => expect(document.activeElement).toHaveTextContent("↑ Show 20 more lines"));

    // Below: 20 more lines, then the file's last 20 of its 138, after which the bar goes.
    fireEvent.click(button("↓ Show 20 more lines"));
    await waitFor(() => expect(drawnText()).toContain("// line 118 of config_test.go, unchanged"), SLOW);
    fireEvent.click(button("↓ Show 20 more lines"));
    await waitFor(() => expect(drawnText()).toContain("// line 138 of config_test.go, unchanged"), SLOW);
    expect(barTexts().some((text) => text.startsWith("↓"))).toBe(false);

    // A live re-read keeps the lines shown and reads none again.
    const calls = fileCalls(host).length;
    host.changed(null);
    await waitFor(() => expect(host.calls("show-review").length).toBeGreaterThan(calls + 1), SLOW);
    await settle();
    expect(drawnText()).toContain("// line 22 of config_test.go, unchanged");
    expect(fileCalls(host)).toHaveLength(calls);
  }, 30_000);

  it("says why it can't load more lines of a review whose commit the local clone no longer has, and keeps the code as it was", async () => {
    const refusal = "whooper-show: can't load more lines: commit 4012ccf3a9d1 is not in the local copy of example-org/widgets";
    openReview(RUN, { diff: HUNKS_PATCH }, { refuse: (action, args) => (action === "show-review" && args.includes("--file") ? refusal : null) });
    await waitFor(() => expect(drawnText()).toContain("want string"), SLOW);
    const all = button("Show 20 hidden lines");
    all.focus();
    fireEvent.click(all);
    const said = await screen.findByText("Can't load more lines: commit 4012ccf3a9d1 is not in the local copy of example-org/widgets.");
    expect(said.closest(".more-lines")).toBe(all.closest(".more-lines"));
    expect(drawnText()).not.toContain("// line 22 of config_test.go");
    expect(document.activeElement).toBe(all);
  }, 30_000);

  it("in the walkthrough, shows more lines above a place's code and above a layer's code", async () => {
    const host = openReview(NAME_RUN);
    await walkthrough();
    const place = await waitFor(() => {
      const found = document.querySelector<HTMLElement>(".place-code");
      expect(found && drawnText(found)).toContain("Create makes a project");
      return found!;
    }, SLOW);
    // places.patch has line 7 already; lines 1 to 6 come from the head file.
    fireEvent.click(button("Show all 7 lines above", place));
    await waitFor(() => expect(drawnText(place)).toContain("// line 1 of create.go, unchanged"), SLOW);
    expect(fileCalls(host)).toEqual([[NAME_RUN, "--file", "internal/projects/create.go", "--side", "head", "--lines", "1-6"]]);
    expect(barTexts(place)).toEqual([]);
    // The removed lines at the file's end still show, and nothing below them is offered.
    expect(drawnText(place)).toContain("func slugify(name string) string {");

    const layer = document.querySelector<HTMLElement>('.walk-file[data-path="internal/projects/create.go"]')!;
    await waitFor(() => expect(drawnText(layer)).toContain("func Create"), SLOW);
    fireEvent.click(button("Show all 9 lines above", layer));
    await waitFor(() => expect(drawnText(layer)).toContain("// line 9 of create.go, unchanged"), SLOW);
    expect(fileCalls(host).at(-1)).toEqual([NAME_RUN, "--file", "internal/projects/create.go", "--side", "head", "--lines", "1-9"]);
  }, 30_000);
});
