import { screen } from "@testing-library/dom";
import { flush } from "solid-js";
import { describe, expect, it } from "vitest";
import { reviewRecords } from "./fixtures";
import { renderWithFakeHost } from "./test/connect";

// A file of its own, as in highlighter.test.tsx.
const STALE = "Couldn't show the diff: Whooper's page changed on disk since it opened, so the diff's highlighter couldn't load.";
// A review without an overview, which opens on its Diff.
const RECORD = reviewRecords().find((r) => r.run_id === "20310727T010246Z-101")!;

describe("a page whose files changed on disk since it opened", () => {
  it("says so when a grammar Vite loads is gone, in place of a blank diff", async () => {
    renderWithFakeHost({ openOnReady: `/reviews/${RECORD.run_id}` });
    await screen.findByRole("article", { name: "internal/cacheconfig/config_test.go" }, { timeout: 15_000 });
    expect(screen.queryByRole("alert", { name: "Couldn't show the diff" })).not.toBeInTheDocument();
    // What Vite's loader dispatches when a chunk it imports is gone.
    window.dispatchEvent(new Event("vite:preloadError"));
    flush();
    expect(screen.getByRole("alert", { name: "Couldn't show the diff" })).toHaveTextContent(STALE);
  }, 30_000);
});
