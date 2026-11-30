import { screen, within } from "@testing-library/dom";
import { describe, expect, it } from "vitest";
import { reviewRecords } from "./fixtures";
import { renderWithFakeHost } from "./test/connect";

// Each case has a file of its own: the page checks its preloaded highlighter chunks once, the first
// time it draws a diff, and a problem it finds lasts as long as the page.
const STALE = "Couldn't show the diff: Whooper's page changed on disk since it opened, so the diff's highlighter couldn't load.";
// A review without an overview, which opens on its Diff.
const RECORD = reviewRecords().find((r) => r.run_id === "20310727T010246Z-101")!;

describe("a page whose files changed on disk before it loaded", () => {
  it("says the diff's highlighter didn't load and offers to reload, in place of a blank diff", async () => {
    // A preloaded chunk under a name the files no longer have, as after a rebuild.
    const gone = Object.assign(document.createElement("link"), { rel: "modulepreload", href: "http://127.0.0.1:9/assets/shiki-gone.js" });
    gone.dataset.highlighter = "";
    document.head.append(gone);
    renderWithFakeHost({ openOnReady: `/reviews/${RECORD.run_id}` });
    const problem = await screen.findByRole("alert", { name: "Couldn't show the diff" }, { timeout: 15_000 });
    expect(problem).toHaveTextContent(STALE);
    expect(within(problem).getByRole("button", { name: "Reload the page" })).toBeInTheDocument();
    expect(within(problem).getByLabelText("The raw patch").textContent).toBe(RECORD.patch);
    expect(document.querySelector("diffs-container")).toBeNull();
  }, 30_000);
});
