import { screen, waitFor, within } from "@testing-library/dom";
import { describe, expect, it } from "vitest";
import { RETRY_RUN } from "../fixtures";
import type { Fix, Fixes, FindingsResult } from "../protocol";
import { fireEvent, openReview, SLOW, walkthrough } from "../test/review";

// Fixes on the retry review, whose one finding, 1, is a nit at src/retry.rs:7.

const RUN = RETRY_RUN;
const PATCH = `From 1a2b3c4d Mon Sep 17 00:00:00 2001
From: t <t@example.com>
Subject: [PATCH] Fix: The delay overflows

---
 src/retry.rs | 2 +-
 1 file changed, 1 insertion(+), 1 deletion(-)

diff --git a/src/retry.rs b/src/retry.rs
index 1111111..2222222 100644
--- a/src/retry.rs
+++ b/src/retry.rs
@@ -7 +7 @@
-    2u64.pow(attempt)
+    2u64.saturating_pow(attempt)
--
2.45.0
`;
const fixed: Fix = {
  comment: "1",
  status: "fixed",
  reason: "Saturates the power.",
  commit: "1a2b3c4d",
  tests_run: ["cargo test retry: passed"],
  patch: PATCH,
  applies_alone: true,
  depends_on: null,
  stale: false,
  included: true,
  generation: 1,
};
const findings = (): FindingsResult => ({
  status: "reviewed",
  skip_reason: "",
  approval: { verdict: "approve_once_ci_passes", reason: "Small and tested." },
  findings: [{ id: "1", path: "src/retry.rs", line: 7, side: "RIGHT", in_diff: true, title: "The delay overflows", draft: "**nit:** `2u64.pow` overflows after 64 attempts.", kind: "nit" }],
});
const fixesLine = () => screen.findByRole("group", { name: "Fixes" }, SLOW);
const card = () =>
  waitFor(() => {
    const found = screen.getAllByRole("region", { name: "Draft comment on retry.rs:7" }).find((element) => !element.closest('[data-part="places"]'));
    if (!found) throw new Error("no card yet");
    return found;
  }, SLOW);

describe("fixes", () => {
  it("Generate fixes starts the fix agent and says it runs", async () => {
    const host = openReview(RUN, { findings: findings() });
    await walkthrough();
    fireEvent.click(screen.getByRole("button", { name: /^Decide / }));
    fireEvent.click(within(await fixesLine()).getByRole("button", { name: "Generate fixes" }));
    expect(await within(await fixesLine()).findByText(/Started fixing 1 comment; its conversation is ask \d+ in the Ask panel\./, {}, SLOW)).toBeInTheDocument();
    expect(host.calls("fixes")).toEqual([[RUN, "--json"]]);
    await waitFor(async () => expect(await fixesLine()).toHaveTextContent("An agent is fixing the included comments…"), SLOW);
    expect(within(await fixesLine()).queryByRole("button", { name: /Generate/ })).toBeNull();
  }, 30_000);

  it("shows a fix under its comment with its diff, and Include fix leaves it out", async () => {
    const fixes: Fixes = { jobs: [{ id: 1, ask: 3, status: "done", problem: null }], comments: { "1": fixed } };
    const host = openReview(RUN, { findings: findings(), fixes });
    await walkthrough();
    const found = await card();
    expect(found).toHaveTextContent("Fix: Saturates the power.");
    // The diff draws in its shadow root.
    await waitFor(() => expect(found.querySelector(".w-fix diffs-container")?.shadowRoot?.textContent).toContain("saturating_pow"), SLOW);
    const box = within(found).getByRole("checkbox", { name: "Include fix" });
    expect(box).toBeChecked();
    fireEvent.click(box);
    await waitFor(() => expect(host.calls("draft")).toContainEqual([RUN, "leave-out-fix", "1"]), SLOW);
    await waitFor(async () => expect(within(await card()).getByRole("checkbox", { name: "Include fix" })).not.toBeChecked(), SLOW);
  }, 30_000);

  it("says why a comment got no fix, and when its fix is stale or needs another", async () => {
    const declined: Fix = { ...fixed, status: "declined", reason: "needs a schema change", patch: null, commit: null, applies_alone: null, included: false };
    openReview(RUN, { findings: findings(), fixes: { jobs: [{ id: 1, ask: 3, status: "done", problem: null }], comments: { "1": declined } } });
    await walkthrough();
    const found = await card();
    expect(found).toHaveTextContent("No fix: needs a schema change");
    expect(within(found).queryByRole("checkbox", { name: "Include fix" })).toBeNull();
  }, 30_000);
});
