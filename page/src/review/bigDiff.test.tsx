import { screen, waitFor, within } from "@testing-library/dom";
import { describe, expect, it } from "vitest";
import { RETRY_RUN } from "../fixtures";
import { fireEvent, openReview, SLOW, walkthrough } from "../test/review";

const bar = () => screen.getByRole("search", { name: "Find in this review" });
const current = () =>
  document.querySelector("[data-find-current]") ??
  [...document.querySelectorAll("diffs-container")].map((host) => host.shadowRoot?.querySelector("[data-find-current]")).find(Boolean) ??
  null;
const codeOf = (layer: string) => [...document.querySelectorAll(`[data-layer="${layer}"] diffs-container`)].map((host) => host.shadowRoot?.textContent ?? "").join("");

describe("a review whose diff wooper show leaves out as too big", () => {
  it("reads its files' parts with --diff and draws the walkthrough, the Diff, and find from them", async () => {
    const host = openReview(RETRY_RUN, {}, { splitDiffs: true });
    await walkthrough();
    await waitFor(() => expect(codeOf("l1")).toContain("pub struct RetryPolicy"), SLOW);
    await waitFor(() => expect(codeOf("l2")).toContain("retry(&policy, body);"), SLOW);
    // Both files are small, so one call reads them, the layers' first.
    expect(host.calls("show-review").filter((args) => args.includes("--diff"))).toEqual([[RETRY_RUN, "--diff", "0-1"]]);
    fireEvent.click(screen.getByRole("button", { name: "Diff" }));
    const list = await screen.findByRole("navigation", { name: "Changed files" }, SLOW);
    expect(within(list).getAllByRole("button", { name: /\.rs/ }).map((button) => button.textContent)).toEqual([expect.stringContaining("retry.rs"), expect.stringContaining("client.rs")]);
    expect(screen.queryByText(/Reading the diff/)).toBeNull();
    fireEvent.keyDown(document.body, { key: "f", metaKey: true });
    fireEvent.input(within(bar()).getByRole("textbox", { name: "Find in this review" }), { target: { value: "try_once(body)" } });
    await waitFor(() => expect(current()?.closest("[data-line]")?.textContent).toContain("try_once(body)"), SLOW);
  }, 30_000);

  it("draws a file whose diff Wooper cut in parts once every part is read, as one file", async () => {
    const host = openReview(RETRY_RUN, {}, { splitDiffs: { partBytes: 120 } });
    await walkthrough();
    await waitFor(() => expect(codeOf("l1")).toContain("pub struct RetryPolicy"), SLOW);
    await waitFor(() => expect(codeOf("l2")).toContain("retry(&policy, body);"), SLOW);
    const reads = host.calls("show-review").filter((args) => args.includes("--diff"));
    // Both files came in several parts each.
    const last = Math.max(...reads.flatMap((args) => args[2].split(/[,-]/).map(Number)));
    expect(last).toBeGreaterThan(3);
    fireEvent.click(screen.getByRole("button", { name: "Diff" }));
    const list = await screen.findByRole("navigation", { name: "Changed files" }, SLOW);
    expect(within(list).getAllByRole("button", { name: /\.rs/ }).map((button) => button.textContent)).toEqual([expect.stringContaining("retry.rs"), expect.stringContaining("client.rs")]);
    expect(screen.queryByText(/Reading the diff/)).toBeNull();
  }, 30_000);
});
