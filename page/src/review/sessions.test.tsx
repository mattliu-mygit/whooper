import { screen, waitFor, within } from "@testing-library/dom";
import { describe, expect, it } from "vitest";
import { RETRY_RUN, retryExplainer, retryOverview } from "../fixtures";
import type { DroppedComment, FindingsResult, SessionsRecord } from "../protocol";
import { foundByText } from "../sessions";
import { fireEvent, openReview, SLOW, walkthrough } from "../test/review";

// A review with two sessions of its agent (src/sessions.rs), on the retry review: one comment both
// sessions found, one only session 1 found that session 2 left out and a check found holds, and one a
// check found doesn't hold, which starts left out.

const RUN = RETRY_RUN;
const overview = () => ({ ...retryOverview(), explainer: retryExplainer() });
/** About this PR's point, as the walkthrough shows it. */
const point = () => waitFor(() => document.querySelector(".walk-about-point")!.textContent, SLOW);
const findings = (): FindingsResult => ({
  status: "reviewed",
  skip_reason: "",
  approval: { verdict: "look_first", reason: "Ran the client tests: the delay overflows." },
  findings: [
    { id: "s1-f1", path: "src/retry.rs", line: 7, side: "RIGHT", in_diff: true, title: "The delay overflows", draft: "`2u64.pow` overflows after 64 attempts.", kind: "caller_visible_bug" },
    { id: "s1-f2", path: "src/retry.rs", line: 3, side: "RIGHT", in_diff: true, title: "Zero attempts never sends", draft: "With `attempts: 0` the loop never sends.", kind: "caller_visible_bug" },
  ],
  dropped: [
    {
      id: "s2-f1",
      path: "src/client.rs",
      line: 2,
      side: "RIGHT",
      in_diff: true,
      title: "Retries a 400",
      body: "**issue:** This retries a 400 too.",
      reason: "Disputed: session 1 left it out (send stops on a 400), and the check found it does not hold: Ran send with a 400 at head: one try.",
    } satisfies DroppedComment,
  ],
});
const sessions = (): SessionsRecord => {
  const other = { ...overview(), explainer: { ...retryExplainer(), point: "Session 2's own point: retries survive a two-second outage." } };
  return {
    count: 2,
    of: 2,
    shown: 1,
    sessions: [
      { n: 1, status: "reviewed", verdict: "look_first", reason: "Ran the client tests: the delay overflows.", findings: 2, failure: null },
      { n: 2, status: "reviewed", verdict: "approve_once_ci_passes", reason: "Read the diff.", findings: 1, failure: null, overview: other, overview_problems: [], examples: null, places_patch: null },
    ],
    findings: {
      "s1-f1": { found_by: [1, 2] },
      "s1-f2": {
        found_by: [1],
        disputed: { dropped_by: 2, drop_id: "s2-d1", drop_reason: "the loop runs once first", check: { valid: true, evidence: "Ran send with attempts 0 at head: no request." } },
      },
    },
    dropped: {
      "s2-f1": {
        found_by: [2],
        disputed: { dropped_by: 1, drop_id: "s1-d1", drop_reason: "send stops on a 400", check: { valid: false, evidence: "Ran send with a 400 at head: one try." } },
      },
    },
  };
};

const renderReview = () => openReview(RUN, { findings: findings(), overview: overview(), sessions: sessions() });
const card = (place: string) =>
  waitFor(() => {
    const found = screen.getAllByRole("region", { name: `Draft comment on ${place}` }).find((element) => !element.closest('[data-part="places"]'));
    if (!found) throw new Error(`no card for ${place} yet`);
    return found;
  }, SLOW);

describe("a review with several sessions", () => {
  it("labels each comment with the sessions that found it, and says why a disputed one stands", async () => {
    renderReview();
    await walkthrough();
    const both = await card("retry.rs:7");
    expect(both.querySelector(".w-thread-meta")).toHaveTextContent("Whooper's draft comment · issue · found by both · retry.rs:7 · included");
    expect(both.querySelector(".w-thread-meta")).toHaveTextContent("found by both");
    expect(both.querySelector(".w-thread-meta")).not.toHaveTextContent("disputed");
    const disputed = await card("retry.rs:3");
    expect(disputed.querySelector(".w-thread-meta")).toHaveTextContent("found by 1 of 2 · disputed");
    expect(disputed).toHaveTextContent("Disputed: Session 2 left it out: the loop runs once first. The check found it holds: Ran send with attempts 0 at head: no request.");
    // The one the check found doesn't hold starts left out, saying why.
    const invalid = await card("client.rs:2");
    expect(invalid.querySelector(".w-thread-meta")).toHaveTextContent("Whooper's draft comment · issue · found by 1 of 2 · disputed · client.rs:2 · left out by Whooper");
    expect(invalid).toHaveTextContent("Left out by Whooper: Disputed: session 1 left it out (send stops on a 400)");
    expect(invalid.querySelector(".w-thread-dispute")).toBeNull();
  }, 30_000);

  it("shows the picked session's walkthrough and switches to the other session's", async () => {
    renderReview();
    await walkthrough();
    const switcher = await screen.findByRole("region", { name: "Sessions" }, SLOW);
    expect(switcher).toHaveTextContent("Walkthrough and examples from session 1 of 2, picked as it said look first.");
    const one = within(switcher).getByRole("button", { name: "Session 1" });
    const two = within(switcher).getByRole("button", { name: "Session 2" });
    expect(one).toHaveAttribute("aria-pressed", "true");
    expect(await point()).toBe(retryExplainer().point);
    fireEvent.click(two);
    await waitFor(() => expect(document.querySelector(".walk-about-point")).toHaveTextContent("Session 2's own point: retries survive a two-second outage."), SLOW);
    expect(within(screen.getByRole("region", { name: "Sessions" })).getByRole("button", { name: "Session 2" })).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByRole("region", { name: "Sessions" })).toHaveTextContent("Whooper picked session 1.");
    // The comments stay the merged ones.
    expect((await card("retry.rs:7")).querySelector(".w-thread-meta")).toHaveTextContent("found by both");
    fireEvent.click(within(screen.getByRole("region", { name: "Sessions" })).getByRole("button", { name: "Session 1" }));
    await waitFor(() => expect(document.querySelector(".walk-about-point")).toHaveTextContent(retryExplainer().point!), SLOW);
  }, 30_000);

  it("says which session failed, and a review with one session shows no switch", async () => {
    const record = sessions();
    record.of = 1;
    record.sessions[1] = { n: 2, status: "failed", verdict: null, reason: null, findings: 0, failure: "the review run passed its 45-minute limit" };
    openReview(RUN, { findings: findings(), overview: overview(), sessions: record });
    const switcher = await screen.findByRole("region", { name: "Sessions" }, SLOW);
    expect(switcher).toHaveTextContent("Session 2 failed: the review run passed its 45-minute limit");
    expect(within(switcher).getByRole("button", { name: "Session 2 · failed" })).toBeDisabled();
  }, 30_000);

  it("words the label for any number of sessions", () => {
    const record = { ...sessions(), of: 3, count: 3 };
    expect(foundByText(record, { found_by: [1, 2, 3] })).toBe("found by all 3");
    expect(foundByText(record, { found_by: [2] })).toBe("found by 1 of 3");
    expect(foundByText({ ...record, of: 2 }, { found_by: [1, 2] })).toBe("found by both");
    // One of two sessions failed: only the other's findings merged, so no agreement to claim.
    expect(foundByText({ ...record, of: 1, count: 2 }, { found_by: [1] })).toBe("found by session 1, the only one that finished");
  });
});

it("a review with one session shows no session switch", async () => {
  openReview(RUN, { findings: findings(), overview: overview() });
  await walkthrough();
  expect(screen.queryByRole("region", { name: "Sessions" })).toBeNull();
}, 30_000);
