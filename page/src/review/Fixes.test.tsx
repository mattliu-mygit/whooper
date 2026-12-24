import { screen, waitFor, within } from "@testing-library/dom";
import { describe, expect, it, vi } from "vitest";
import { RETRY_RUN } from "../fixtures";
import type { Fix, Fixes, FindingsResult } from "../protocol";
import { enabled, fireEvent, openReview, SLOW, walkthrough } from "../test/review";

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
const card = (line = 7) =>
  waitFor(() => {
    const found = screen.getAllByRole("region", { name: `Draft comment on retry.rs:${line}` }).find((element) => !element.closest('[data-part="places"]'));
    if (!found) throw new Error("no card yet");
    return found;
  }, SLOW);
/** Findings 1 and 2, nits on lines 7 and 9, with a fix each, 2's needing 1's. */
const twoFixes = () => {
  const two = findings();
  two.findings.push({ id: "2", path: "src/retry.rs", line: 9, side: "RIGHT", in_diff: true, title: "The cap is missing", draft: "**nit:** Cap it.", kind: "nit" });
  const needing: Fix = { ...fixed, comment: "2", reason: "Caps it.", applies_alone: false, depends_on: ["1"] };
  const fixes: Fixes = { jobs: [{ id: 1, ask: 3, status: "done", problem: null }], comments: { "1": fixed, "2": needing } };
  return { findings: two, fixes };
};
const includeBox = async (line: number) => within(await card(line)).getByRole("checkbox", { name: "Include fix" });
const fullReads = (host: { calls: (action: string) => string[][] }) => host.calls("show-review").filter((args) => args.length === 1).length;

describe("fixes", () => {
  it("Generate fixes starts the fix agent and says it runs", async () => {
    const host = openReview(RUN, { findings: findings() });
    await walkthrough();
    fireEvent.click(screen.getByRole("button", { name: /^Decide / }));
    fireEvent.click(within(await fixesLine()).getByRole("button", { name: "Generate fixes" }));
    // One line says it runs and where to follow it, with no notice box beside it.
    await waitFor(async () => expect(await fixesLine()).toHaveTextContent("Fixing the included comments… Follow it as Fixes in the Ask panel."), SLOW);
    expect(host.calls("fixes")).toEqual([[RUN, "--json"]]);
    await waitFor(async () => expect((await fixesLine()).querySelector(".pt-feedback")).toBeNull(), SLOW);
    expect(within(await fixesLine()).queryByRole("button", { name: /Generate/ })).toBeNull();
  }, 30_000);

  it("says a fix agent is starting in the status line's own text, with no notice box", async () => {
    let go!: () => void;
    const started = new Promise<void>((resolve) => (go = resolve));
    openReview(RUN, { findings: findings() }, { wait: (action) => (action === "fixes" ? started : undefined) });
    await walkthrough();
    fireEvent.click(screen.getByRole("button", { name: /^Decide / }));
    fireEvent.click(within(await fixesLine()).getByRole("button", { name: "Generate fixes" }));
    const line = await fixesLine();
    await waitFor(() => expect(within(line).getByRole("status")).toHaveTextContent("Starting a fix agent…"));
    expect(within(line).getByRole("status")).toHaveClass("w-hint");
    expect(line.querySelector(".pt-feedback")).toBeNull();
    go();
    await waitFor(async () => expect(await fixesLine()).toHaveTextContent("Fixing the included comments…"), SLOW);
    expect((await fixesLine()).querySelector(".pt-feedback")).toBeNull();
  }, 30_000);

  it("offers Generate fixes only when an included comment isn't a question", async () => {
    const asks = findings();
    asks.findings[0] = { ...asks.findings[0], draft: "**question:** Why no cap?", kind: "question" };
    openReview(RUN, { findings: asks });
    await walkthrough();
    fireEvent.click(screen.getByRole("button", { name: /^Decide / }));
    expect(await screen.findByRole("group", { name: "Your decision" }, SLOW)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Generate fixes/ })).toBeNull();
  }, 30_000);

  it("offers no Generate fixes when the included comments are a question and a request for evidence", async () => {
    const asks = findings();
    asks.findings[0] = { ...asks.findings[0], draft: "**question:** Why no cap?", kind: "question" };
    asks.findings.push({ id: "2", path: "src/retry.rs", line: 9, side: "RIGHT", in_diff: true, title: "Show the retries", draft: "Could you run the flaky test 50 times on main and here and link both?", kind: "evidence" });
    openReview(RUN, { findings: asks });
    await walkthrough();
    fireEvent.click(screen.getByRole("button", { name: /^Decide / }));
    expect(await screen.findByRole("group", { name: "Your decision" }, SLOW)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Generate fixes/ })).toBeNull();
  }, 30_000);

  it("offers Generate fixes when a question and a comment that isn't one are included", async () => {
    const mixed = findings();
    mixed.findings.push({ id: "2", path: "src/retry.rs", line: 9, side: "RIGHT", in_diff: true, title: "Why retry forever?", draft: "**question:** Why no cap?", kind: "question" });
    openReview(RUN, { findings: mixed });
    await walkthrough();
    fireEvent.click(screen.getByRole("button", { name: /^Decide / }));
    expect(within(await fixesLine()).getByRole("button", { name: "Generate fixes" })).toBeInTheDocument();
  }, 30_000);

  it("offers no Generate fixes again when every included comment has a current fix", async () => {
    openReview(RUN, { findings: findings(), fixes: { jobs: [{ id: 1, ask: 3, status: "done", problem: null }], comments: { "1": fixed } } });
    await walkthrough();
    fireEvent.click(screen.getByRole("button", { name: /^Decide / }));
    const line = await fixesLine();
    expect(line).toHaveTextContent("Fixes: 1 fixed");
    expect(within(line).queryByRole("button", { name: /Generate fixes/ })).toBeNull();
  }, 30_000);

  it("offers Generate fixes again for an included comment whose fix is stale", async () => {
    openReview(RUN, { findings: findings(), fixes: { jobs: [{ id: 1, ask: 3, status: "done", problem: null }], comments: { "1": { ...fixed, stale: true } } } });
    await walkthrough();
    fireEvent.click(screen.getByRole("button", { name: /^Decide / }));
    expect(within(await fixesLine()).getByRole("button", { name: "Generate fixes again" })).toBeInTheDocument();
  }, 30_000);

  it("shows what the fix agent waits on at the top of the review, and Approve answers it once Prompting Time confirms it", async () => {
    const approval = {
      id: "1",
      title: "Run git commit",
      detail: "git commit -qam Fix",
      options: [
        { option_id: "no", label: "No", kind: "reject_once" as const },
        { option_id: "yes-once", label: "Yes", kind: "allow_once" as const },
      ],
      asked_at: "2031-07-27T03:07:00Z",
    };
    const fixes: Fixes = { jobs: [{ id: 1, ask: 3, status: "fixing", problem: null, approvals: [approval] }], comments: {} };
    const confirmApproval = vi.fn().mockResolvedValue(true);
    const host = openReview(RUN, { findings: findings(), fixes }, { confirmApproval });
    const banner = await screen.findByRole("alert", { name: "The fix agent asks: Run git commit" }, SLOW);
    expect(banner).toHaveTextContent("git commit -qam Fix");
    await walkthrough();
    fireEvent.click(screen.getByRole("button", { name: /^Decide / }));
    expect(await fixesLine()).toHaveTextContent("The fix agent waits on your approval, at the top of the review.");
    fireEvent.click(within(banner).getByRole("button", { name: "Approve" }));
    await waitFor(() => expect(host.calls("answer-approval")).toEqual([[RUN, "1", "yes-once"]]));
    await waitFor(() => expect(confirmApproval).toHaveBeenCalledTimes(1));
    expect(JSON.parse(confirmApproval.mock.calls[0][0] as string)).toMatchObject({ context: expect.stringMatching(/^Whooper fix agent: /), agent_asks: "Run git commit", option_id: "yes-once" });
    await waitFor(() => expect(screen.queryByRole("alert", { name: "The fix agent asks: Run git commit" })).toBeNull(), SLOW);
    expect(await fixesLine()).toHaveTextContent("Fixing the included comments…");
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
    // With no fix included, the decision offers no Commit fixes box.
    fireEvent.click(screen.getByRole("button", { name: /^Decide / }));
    expect(screen.getByRole("radio", { name: "Comment" })).toBeInTheDocument();
    expect(screen.queryByRole("checkbox", { name: /^Commit / })).toBeNull();
    // The line counts only what the agent made, and offers Generate fixes again as a link.
    const line = await fixesLine();
    expect(line.querySelector(".w-hint")).toHaveTextContent(/^Fixes: 1 declined$/);
    expect(within(line).getByRole("button", { name: "Generate fixes again" })).toHaveClass("w-link");
  }, 30_000);

  it("shows a fix carried from the earlier review as fixed, with a note, and no fix job", async () => {
    const carried: Fix = { ...fixed, carried_from: { run_id: "20310726T010246Z-12", generation: 1, comment: "3" } };
    openReview(RUN, { findings: findings(), fixes: { jobs: [], comments: { "1": carried } } });
    await walkthrough();
    const found = await card();
    expect(found.querySelector(".w-fix .w-hint")).toHaveTextContent(/^Fix: Saturates the power\. · carried from the earlier review$/);
    expect(within(found).getByRole("checkbox", { name: "Include fix" })).toBeChecked();
    // Its comment has a current fix, so there is nothing to generate, and no job to tell of.
    fireEvent.click(screen.getByRole("button", { name: /^Decide / }));
    expect(screen.queryByRole("group", { name: "Fixes" })).toBeNull();
    expect(screen.getByRole("checkbox", { name: "Commit 1 fix" })).toBeInTheDocument();
  }, 30_000);

  it("says Fixes: none made when the agent made no fix", async () => {
    openReview(RUN, { findings: findings(), fixes: { jobs: [{ id: 1, ask: 3, status: "done", problem: null }], comments: {} } });
    await walkthrough();
    fireEvent.click(screen.getByRole("button", { name: /^Decide / }));
    expect((await fixesLine()).querySelector(".w-hint")).toHaveTextContent(/^Fixes: none made$/);
  }, 30_000);

  it("Comment with Commit 1 fix submits with --with-fixes, and the confirmation names the push", async () => {
    const shown: string[] = [];
    const fixes: Fixes = { jobs: [{ id: 1, ask: 3, status: "done", problem: null }], comments: { "1": fixed } };
    const host = openReview(RUN, { findings: findings(), fixes }, { confirmSubmit: (text) => (shown.push(text), true) });
    await walkthrough();
    fireEvent.click(screen.getByRole("button", { name: /^Decide / }));
    const bar = screen.getByRole("group", { name: "Your decision" });
    // Two radios and one box, not a radio for each with fixes committed.
    expect(within(bar).getAllByRole("radio")).toHaveLength(2);
    expect(within(bar).getByText(/^Fixes: 1 fixed$/)).toBeInTheDocument();
    expect(within(bar).getByRole("checkbox", { name: "Commit 1 fix" })).not.toBeChecked();
    fireEvent.click(within(bar).getByRole("checkbox", { name: "Commit 1 fix" }));
    fireEvent.click(within(bar).getByRole("radio", { name: "Comment" }));
    await waitFor(() => expect(within(bar).getByRole("radio", { name: "Comment" })).toBeChecked(), SLOW);
    expect(within(bar).getByRole("checkbox", { name: "Commit 1 fix" })).toBeChecked();
    fireEvent.click(await enabled(() => within(screen.getByRole("group", { name: "Your decision" })).getByRole("button", { name: "Submit review" })));
    await waitFor(() => expect(host.calls("submit")).toEqual([[RUN, "--with-fixes"]]), SLOW);
    await waitFor(() => expect(shown[0]).toMatch(/pushes 1 fix commit to \S+ branch pr-\d+, then posts the review at the new head/), SLOW);
  }, 30_000);

  it("Approve with Commit 1 fix on a fork that blocks pushes names the finding the fix would address", async () => {
    const shown: string[] = [];
    const bug = findings();
    bug.findings[0].kind = "caller_visible_bug";
    const fixes: Fixes = { jobs: [{ id: 1, ask: 3, status: "done", problem: null }], comments: { "1": fixed } };
    const wontPush = "the PR's branch is in the fork fork-owner/repo, whose author doesn't let maintainers push to it";
    const host = openReview(RUN, { findings: bug, fixes }, { confirmSubmit: (text) => (shown.push(text), true), wontPush });
    await walkthrough();
    fireEvent.click(screen.getByRole("button", { name: /^Decide / }));
    const bar = screen.getByRole("group", { name: "Your decision" });
    fireEvent.click(within(bar).getByRole("radio", { name: "Approve" }));
    fireEvent.click(within(bar).getByRole("checkbox", { name: "Commit 1 fix" }));
    await waitFor(() => expect(within(bar).getByRole("radio", { name: "Approve" })).toBeChecked(), SLOW);
    expect(within(bar).getByRole("checkbox", { name: "Commit 1 fix" })).toBeChecked();
    fireEvent.click(await enabled(() => within(screen.getByRole("group", { name: "Your decision" })).getByRole("button", { name: "Submit review" })));
    await waitFor(() => expect(host.refusals).toEqual([11]), SLOW);
    expect(shown).toEqual([]);
    expect(await screen.findByText(/Whooper flagged a bug on this PR: The delay overflows/, {}, SLOW)).toBeInTheDocument();
  }, 30_000);

  it("Approve with Commit 1 fix asks to approve anyway when a comment the fixes don't address is left, and Approve anyway sends both flags", async () => {
    const shown: string[] = [];
    const open = findings();
    open.approval = { verdict: "look_first", reason: "Ask why it retries forever." };
    open.findings.push({ id: "2", path: "src/retry.rs", line: 9, side: "RIGHT", in_diff: true, title: "Why retry forever?", draft: "**question:** Why no cap?", kind: "question" });
    const fixes: Fixes = { jobs: [{ id: 1, ask: 3, status: "done", problem: null }], comments: { "1": fixed } };
    const host = openReview(RUN, { findings: open, fixes }, { confirmSubmit: (text) => (shown.push(text), true) });
    await walkthrough();
    fireEvent.click(screen.getByRole("button", { name: /^Decide / }));
    const bar = () => screen.getByRole("group", { name: "Your decision" });
    fireEvent.click(within(bar()).getByRole("radio", { name: "Approve" }));
    await waitFor(() => expect(within(bar()).getByRole("radio", { name: "Approve" })).toBeChecked(), SLOW);
    fireEvent.click(within(bar()).getByRole("checkbox", { name: "Commit 1 fix" }));
    // Choosing Approve keeps the box checked, as choosing the box keeps Approve.
    await waitFor(() => expect(within(bar()).getByRole("checkbox", { name: "Commit 1 fix" })).toBeChecked(), SLOW);
    expect(within(bar()).getByRole("radio", { name: "Approve" })).toBeChecked();
    fireEvent.click(await enabled(() => within(bar()).getByRole("button", { name: "Submit review" })));
    // The page asks first, so Prompting Time's confirmation, whose only way past is Close, never shows.
    expect(await screen.findByText(/Whooper flagged a question on this PR: Why retry forever\?/, {}, SLOW)).toBeInTheDocument();
    expect(host.calls("submit")).toEqual([]);
    fireEvent.click(await enabled(() => within(bar()).getByRole("button", { name: "Approve anyway" })));
    await waitFor(() => expect(host.calls("submit")).toEqual([[RUN, "--with-fixes", "--approve-anyway"]]), SLOW);
    expect(shown).toHaveLength(1);
  }, 30_000);

  it("Include fix checks the box and counts the fix the moment the draft is saved, with no success text", async () => {
    const shown = twoFixes();
    shown.fixes.comments["1"] = { ...fixed, included: false };
    shown.fixes.comments["2"] = { ...shown.fixes.comments["2"], included: false };
    const drafts = { event: "COMMENT" as const, message: "", findings: { "1": { included: true, fix_included: false }, "2": { included: true } } };
    const host = openReview(RUN, { ...shown, drafts });
    await walkthrough();
    fireEvent.click(screen.getByRole("button", { name: /^Decide / }));
    expect(await includeBox(7)).not.toBeChecked();
    // 2's fix needs 1's, which is left out, so it is out too.
    expect(await includeBox(9)).not.toBeChecked();
    expect(screen.queryByRole("checkbox", { name: /^Commit / })).toBeNull();
    const reads = fullReads(host);
    fireEvent.click(await includeBox(7));
    await waitFor(() => expect(host.calls("draft")).toContainEqual([RUN, "include-fix", "1"]), SLOW);
    await waitFor(async () => expect(await includeBox(7)).toBeChecked(), SLOW);
    expect(await includeBox(9)).toBeChecked();
    expect(screen.getByRole("checkbox", { name: "Commit 2 fixes" })).toBeInTheDocument();
    await waitFor(async () => expect(await includeBox(7)).toBeEnabled(), SLOW);
    expect(fullReads(host)).toBe(reads);
    expect(await card(7)).not.toHaveTextContent(/is included|stays out/);
  }, 30_000);

  it("a fix that needs another is included with it by default, and out once that one is left out", async () => {
    const host = openReview(RUN, twoFixes());
    await walkthrough();
    fireEvent.click(screen.getByRole("button", { name: /^Decide / }));
    expect(await includeBox(9)).toBeChecked();
    expect(screen.getByRole("checkbox", { name: "Commit 2 fixes" })).toBeInTheDocument();
    const reads = fullReads(host);
    fireEvent.click(await includeBox(7));
    await waitFor(() => expect(host.calls("draft")).toContainEqual([RUN, "leave-out-fix", "1"]), SLOW);
    await waitFor(async () => expect(await includeBox(9)).not.toBeChecked(), SLOW);
    expect(await includeBox(7)).not.toBeChecked();
    expect(screen.queryByRole("checkbox", { name: /^Commit / })).toBeNull();
    expect(fullReads(host)).toBe(reads);
    expect(await card(7)).not.toHaveTextContent(/stays out/);
  }, 30_000);

  it("a fix that needs another is out by default once that one's comment is left out", async () => {
    const host = openReview(RUN, twoFixes());
    await walkthrough();
    expect(await includeBox(9)).toBeChecked();
    fireEvent.click(await enabled(() => within(screen.getAllByRole("region", { name: "Draft comment on retry.rs:7" })[0]).getByRole("button", { name: "Leave out" })));
    await waitFor(() => expect(host.calls("draft")).toContainEqual([RUN, "leave-out", "1"]), SLOW);
    await waitFor(async () => expect(await includeBox(9)).not.toBeChecked(), SLOW);
  }, 30_000);

  it("says why Include fix failed and keeps the box as the drafts have it", async () => {
    const fixes: Fixes = { jobs: [{ id: 1, ask: 3, status: "done", problem: null }], comments: { "1": fixed } };
    openReview(RUN, { findings: findings(), fixes }, { refuse: (action) => (action === "draft" ? "whooper-draft: the review was submitted" : null) });
    await walkthrough();
    fireEvent.click(await includeBox(7));
    expect(await within(await card()).findByRole("alert", {}, SLOW)).toHaveTextContent("Failed: whooper-draft: the review was submitted");
    await waitFor(async () => expect(await includeBox(7)).toBeChecked(), SLOW);
  }, 30_000);

  it("leaving the only fix out takes the Commit fixes box away", async () => {
    const fixes: Fixes = { jobs: [{ id: 1, ask: 3, status: "done", problem: null }], comments: { "1": fixed } };
    openReview(RUN, { findings: findings(), fixes });
    await walkthrough();
    fireEvent.click(within(await card()).getByRole("checkbox", { name: "Include fix" }));
    fireEvent.click(screen.getByRole("button", { name: /^Decide / }));
    await waitFor(() => expect(screen.queryByRole("checkbox", { name: /^Commit / })).toBeNull(), SLOW);
  }, 30_000);
});
