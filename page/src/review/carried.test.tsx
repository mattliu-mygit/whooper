import { screen, waitFor, within } from "@testing-library/dom";
import { describe, expect, it, vi, type Mock } from "vitest";
import { RETRY_RUN } from "../fixtures";
import type { AddedComment, Carried, Drafts } from "../protocol";
import { enabled, fireEvent, openReview, press, SLOW, walkthrough } from "../test/review";

// The drafts the retry review carried in from the PR's previous review (src/carried.rs): the user's
// edit of a question finding there, which still applies; the user's comment, which the review said to
// check; one the review called fixed; and one whose line is gone.

const RUN = RETRY_RUN;
const FROM = "20310726T020000Z-131";
const carried = (id: string, status: Carried["status"], extra: Partial<Carried> = {}): Carried => ({ run_id: FROM, id, status, how: "review", ...extra });
const COMMENTS: AddedComment[] = [
  { id: "carried-1", path: "src/retry.rs", line: 3, side: "RIGHT", text: "**question:** Why are the fields public?", origin: "finding", kind: "question", title: "Public fields", carried: carried("2", "still_applies") },
  { id: "carried-2", path: "src/client.rs", line: 2, side: "RIGHT", text: "Five feels arbitrary.", origin: "user", carried: carried("you-1", "check_nearby", { note: "Check this still applies: lines 1–3 changed" }) },
  { id: "carried-3", path: "src/retry.rs", line: 5, side: "RIGHT", text: "Name this better.", origin: "user", carried: carried("you-2", "fixed", { reason: "Fixed in a1b2c3d: renamed" }) },
  {
    id: "carried-4",
    path: "src/client.rs",
    line: null,
    side: "RIGHT",
    text: "The old loop retried three times.",
    origin: "user",
    carried: carried("you-3", "line_gone", { how: "line", reason: "line gone — check placement: it was on src/client.rs:9 at 0123456789ab" }),
  },
];
const drafts = (): Drafts => ({
  event: "COMMENT",
  message: "",
  findings: { "1": { included: true }, "carried-1": { included: true }, "carried-2": { included: true } },
  comments: structuredClone(COMMENTS),
});

const renderReview = (options: Parameters<typeof openReview>[2] = {}) => openReview(RUN, { drafts: drafts(), safe_to_approve: false }, options);
const card = (place: string) =>
  waitFor(() => {
    const found = screen.getAllByRole("region", { name: `Draft comment on ${place}` }).find((element) => !element.closest('[data-part="places"]'));
    if (!found) throw new Error(`no card for ${place} yet`);
    return found;
  }, SLOW);
const submitBar = () => screen.getByRole("region", { name: "Submit review" });
const confirmed = (confirmSubmit: Mock) => {
  const shown = confirmSubmit.mock.calls[0][0] as string;
  return JSON.parse(shown.slice(shown.indexOf("{")));
};

describe("a draft carried in from the previous review", () => {
  it("shows as the user's draft labeled from the previous review, with the review's note, and fixed or lost ones left out by Whooper with why", async () => {
    renderReview();
    await walkthrough();
    // The comment the review said to check sits at place 2, client.rs's lines.
    press("j");
    const nearby = await within(screen.getByRole("tabpanel")).findByRole("region", { name: "Draft comment on client.rs:2" }, SLOW);
    expect(nearby.querySelector(".w-thread-meta")?.textContent).toBe("You · draft comment · from your previous review, check nearby · client.rs:2 · included");
    expect(nearby.querySelector(".w-thread-note")).toHaveTextContent("Check this still applies: lines 1–3 changed");
    fireEvent.click(screen.getByRole("button", { name: "Diff" }));
    const question = await card("retry.rs:3");
    expect(question.querySelector(".w-thread-meta")?.textContent).toBe("Whooper's draft comment · question · from your previous review, still applies · retry.rs:3 · included");
    expect(question).toHaveTextContent("Why are the fields public?");
    const fixed = await card("retry.rs:5");
    expect(fixed).toHaveClass("w-thread-left-out");
    expect(fixed.querySelector(".w-thread-meta")?.textContent).toBe("You · draft comment · from your previous review, fixed · retry.rs:5 · left out by Whooper");
    expect(fixed).toHaveTextContent("Left out by Whooper: Fixed in a1b2c3d: renamed");
    expect(fixed).toHaveTextContent("Name this better.");
    expect(submitBar()).toHaveTextContent("3 included · 0 left out · 2 left out by Whooper");
  }, 30_000);

  it("says when the review didn't check one, and starts one that doesn't hold left out with the evidence", async () => {
    const judged = drafts();
    judged.comments![0].carried = carried("2", "unchecked", { how: "line", note: "Whooper carried this by line; the review didn't check it" });
    judged.comments![2].carried = carried("you-2", "doesnt_hold", { reason: "Doesn't hold: retry.rs:5 is named by the API" });
    openReview(RUN, { drafts: judged, safe_to_approve: false });
    await walkthrough();
    fireEvent.click(screen.getByRole("button", { name: "Diff" }));
    const question = await card("retry.rs:3");
    expect(question.querySelector(".w-thread-meta")?.textContent).toBe("Whooper's draft comment · question · from your previous review, not checked · retry.rs:3 · included");
    expect(question.querySelector(".w-thread-note")).toHaveTextContent("Whooper carried this by line; the review didn't check it");
    const wrong = await card("retry.rs:5");
    expect(wrong.querySelector(".w-thread-meta")?.textContent).toBe("You · draft comment · from your previous review, doesn't hold · retry.rs:5 · left out by Whooper");
    expect(wrong).toHaveTextContent("Left out by Whooper: Doesn't hold: retry.rs:5 is named by the API");
  }, 30_000);

  it("puts one whose line is gone among the other draft comments, on its file alone", async () => {
    renderReview();
    await walkthrough();
    const others = await screen.findByRole("region", { name: /^Other draft comments/ }, SLOW);
    const lost = within(others).getByRole("region", { name: "Draft comment on client.rs" });
    expect(lost).toHaveTextContent("left out by Whooper");
    expect(lost).toHaveTextContent("Left out by Whooper: line gone — check placement: it was on src/client.rs:9 at 0123456789ab");
    expect(lost).toHaveTextContent("The old loop retried three times.");
  }, 30_000);

  it("argues against approving when it was a question, until the user leaves it out", async () => {
    const host = renderReview();
    await walkthrough();
    expect(screen.getByRole("region", { name: "Verdict" })).toHaveTextContent("Approve once CI passes · has a question");
    // The banner counts the carried drafts that still apply beside the review's new findings.
    expect(screen.getByRole("region", { name: "Verdict" }).querySelector(".verdict-banner-meta")).toHaveTextContent(/· 1 new finding · 2 drafts still apply$/);
    host.changeFromElsewhere(RUN, "leave-out", "carried-1");
    await waitFor(() => expect(screen.queryByText("has a question", { exact: false })).not.toBeInTheDocument(), SLOW);
    expect(screen.getByRole("region", { name: "Verdict" }).querySelector(".verdict-banner-meta")).toHaveTextContent(/· 1 new finding · 1 draft still applies$/);
  }, 30_000);

  it("posts one from a finding as the finding would, with the vetted line and its label, and the user's own as written", async () => {
    const confirmSubmit = vi.fn().mockResolvedValue(true);
    renderReview({ confirmSubmit });
    await walkthrough();
    fireEvent.click(screen.getByRole("button", { name: "Diff" }));
    await card("retry.rs:3");
    fireEvent.click(await enabled(() => within(submitBar()).getByRole("button", { name: "Submit review" })));
    await waitFor(() => expect(confirmSubmit).toHaveBeenCalled(), SLOW);
    expect(confirmed(confirmSubmit).comments).toEqual([
      { path: "src/retry.rs", line: 7, side: "RIGHT", body: "AI comment (vetted)\n\n**nit:** `2u64.pow` overflows after 64 attempts." },
      { path: "src/retry.rs", line: 3, side: "RIGHT", body: "AI comment (vetted)\n\n**question:** Why are the fields public?" },
      { path: "src/client.rs", line: 2, side: "RIGHT", body: "Five feels arbitrary." },
    ]);
  }, 30_000);
});
