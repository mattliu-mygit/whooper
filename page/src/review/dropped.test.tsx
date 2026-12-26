import { screen, waitFor, within } from "@testing-library/dom";
import { describe, expect, it, vi, type Mock } from "vitest";
import { RETRY_RUN } from "../fixtures";
import type { DroppedComment, FindingsResult, OverviewProblem } from "../protocol";
import { enabled, fireEvent, openReview, press, SLOW, walkthrough } from "../test/review";
import { getStatus } from "../test/status";

// The candidate comments the review left out (findings.json's dropped), on the retry review: a safe
// run whose one finding is a nit, so its drafts start as an approval of that nit.

const RUN = RETRY_RUN;
/** A question at place 2's lines, a comment with no label on a line no place holds, and a nit on no line. */
const DROPPED: DroppedComment[] = [
  {
    id: "d1",
    path: "src/client.rs",
    line: 2,
    side: "RIGHT",
    in_diff: true,
    title: "Five attempts could be a setting",
    body: "**question:** Should five attempts be a setting?",
    reason: "The PR's description says the uploads team chose five.",
  },
  { id: "d2", path: "src/retry.rs", line: 3, side: "RIGHT", in_diff: true, title: "Derive Debug", body: "`RetryPolicy` could derive `Debug`.", reason: "No caller prints it." },
  { id: "d3", path: "src/client.rs", side: "RIGHT", in_diff: false, title: "Old loop", body: "**nit:** The old loop is gone.", reason: "It's on no line of the diff." },
];
const findings = (): FindingsResult => ({
  status: "reviewed",
  skip_reason: "",
  approval: { verdict: "approve_once_ci_passes", reason: "Small and tested." },
  findings: [{ id: "1", path: "src/retry.rs", line: 7, side: "RIGHT", in_diff: true, title: "The delay overflows", draft: "**nit:** `2u64.pow` overflows after 64 attempts.", kind: "nit" }],
  dropped: structuredClone(DROPPED),
});
const SKIPPED: OverviewProblem = { action: "couldn't read", item: "left-out comment", at: "dropped[3]", title: "No reason", reason: "dropped[3] lacks reason" };

const renderReview = (options: Parameters<typeof openReview>[2] = {}) => openReview(RUN, { findings: findings(), dropped_problems: [SKIPPED] }, options);
const panel = () => screen.getByRole("tabpanel");
/** A draft comment's card outside Places to look: under its line, or among the other draft comments. */
const card = (place: string) =>
  waitFor(() => {
    const found = screen.queryAllByRole("region", { name: `Draft comment on ${place}` })[0];
    if (!found) throw new Error(`no card for ${place} yet`);
    return found;
  }, SLOW);
const headButtons = (element: HTMLElement) => [...element.querySelectorAll(".w-thread-head button")].map((button) => button.textContent);
const changes = (host: ReturnType<typeof renderReview>) => host.calls("draft").filter((args) => args.length > 1);
const submitBar = () => screen.getByRole("region", { name: "Submit review" });
const toDiff = async () => {
  fireEvent.click(screen.getByRole("button", { name: "Diff" }));
  return card("retry.rs:3");
};
const confirmed = (confirmSubmit: Mock) => {
  const shown = confirmSubmit.mock.calls[0][0] as string;
  return JSON.parse(shown.slice(shown.indexOf("{")));
};

describe("a candidate comment the review left out", () => {
  it("shows as a draft comment that starts left out by Wooper, with why, at its place, among the others, and in the counts", async () => {
    renderReview();
    await walkthrough();
    press("j");
    const atPlace = await within(panel()).findByRole("region", { name: "Draft comment on src/client.rs:2 in Places to look" }, SLOW);
    expect(atPlace).toHaveTextContent("Wooper's draft comment · question · client.rs:2 · left out by Wooper");
    expect(atPlace).toHaveTextContent("Left out by Wooper: The PR's description says the uploads team chose five.");
    expect(atPlace).toHaveTextContent("Five attempts could be a setting");
    expect(atPlace).not.toHaveClass("w-thread-folded");
    expect(headButtons(atPlace)).toEqual(["Include", "Discard"]);
    // The one with no label is a suggestion, and the one on no line names only its file.
    const others = await screen.findByRole("region", { name: /^Other draft comments/ }, SLOW);
    expect(within(others).getByRole("region", { name: "Draft comment on retry.rs:3" })).toHaveTextContent("Wooper's draft comment · suggestion · retry.rs:3 · left out by Wooper");
    expect(within(others).getByRole("region", { name: "Draft comment on client.rs" })).toHaveTextContent("Left out by Wooper: It's on no line of the diff.");
    expect(screen.getByRole("button", { name: /^Decide / })).toHaveTextContent("1 included · 0 left out · 3 left out by Wooper");
    // What Wooper skipped of the list, as it says what it left out of the overview.
    expect(screen.getByText("Wooper couldn't read 1 left-out comment: dropped[3] lacks reason.")).toBeInTheDocument();

    await toDiff();
    expect(submitBar()).toHaveTextContent("1 included · 0 left out · 3 left out by Wooper");
  }, 30_000);

  it("shows its whole title and comment until the user includes or leaves it out, in Places to look, among the others, and in the Diff", async () => {
    const title = "Evaluations with two models that share a name read each other's scores, so the second one's table shows the first one's numbers";
    const lines = Array.from({ length: 14 }, (_, i) => `Line ${i + 1} of why.`);
    const long: DroppedComment = { id: "d4", path: "src/retry.rs", line: 5, side: "RIGHT", in_diff: true, title, body: `**issue:** Two models collide.\n\n${lines.join("\n")}`, reason: "A later PR in the stack renames them." };
    const host = openReview(RUN, { findings: { ...findings(), dropped: [...structuredClone(DROPPED), long] } });
    await walkthrough();
    press("j");
    const atPlace = await within(panel()).findByRole("region", { name: "Draft comment on src/client.rs:2 in Places to look" }, SLOW);
    // The title is its own wrapping line, not the one-line summary a folded card cuts with an ellipsis.
    expect(atPlace.querySelector(".w-thread-summary")).toBeNull();
    expect(atPlace.querySelector(".w-thread-title")).toHaveTextContent("Five attempts could be a setting");
    expect(within(atPlace).getByText("question:", { selector: "strong" })).toBeInTheDocument();
    expect(atPlace).toHaveTextContent("Should five attempts be a setting?");
    expect(within(atPlace).queryByRole("button", { name: "Show all" })).toBeNull();

    const others = await screen.findByRole("region", { name: /^Other draft comments/ }, SLOW);
    const d2 = within(others).getByRole("region", { name: "Draft comment on retry.rs:3" });
    expect(within(d2).getByText("RetryPolicy", { selector: "code" })).toBeInTheDocument();
    expect(d2).toHaveClass("w-thread-left-out");
    // Shaded as a comment the user left out is (app.css), since it doesn't post either.
    expect(d2).toHaveAttribute("data-included", "no");

    // In the Diff, a comment of more than 12 lines shows its start, cut, with Show all.
    fireEvent.click(screen.getByRole("button", { name: "Diff" }));
    const d4 = await card("retry.rs:5");
    expect(d4.querySelector(".w-thread-title")?.textContent).toBe(title);
    const body = d4.querySelector<HTMLElement>(".w-thread-body")!;
    expect(body).toHaveTextContent("Line 14 of why.");
    expect(body).toHaveAttribute("data-clip");
    const more = within(d4).getByRole("button", { name: "Show all" });
    expect(more).toHaveAttribute("aria-controls", body.id);
    expect(more).toHaveAttribute("aria-expanded", "false");
    fireEvent.click(more);
    expect(body).not.toHaveAttribute("data-clip");
    expect(within(d4).getByRole("button", { name: "Show less" })).toHaveAttribute("aria-expanded", "true");

    // Left out by the user, it folds to one line as the user's other left-out drafts do.
    host.changeFromElsewhere(RUN, "leave-out", "d4");
    await waitFor(() => expect(d4).toHaveClass("w-thread-folded"), SLOW);
    expect(d4.querySelector(".w-thread-title")).toBeNull();
    expect(d4.querySelector(".w-thread-body")).toBeNull();
  }, 30_000);

  it("includes one, which shows its comment and posts it with the vetted line once edited, and leaving it out again is the user's", async () => {
    const confirmSubmit = vi.fn().mockResolvedValue(true);
    const host = renderReview({ confirmSubmit });
    await walkthrough();
    const d2 = await toDiff();
    fireEvent.click(within(d2).getByRole("button", { name: "Include" }));
    await waitFor(() => expect(d2).toHaveTextContent("Wooper's draft comment · suggestion · retry.rs:3 · included"));
    expect(within(d2).getByText("RetryPolicy", { selector: "code" })).toBeInTheDocument();
    await waitFor(() => expect(submitBar()).toHaveTextContent("2 included · 0 left out · 2 left out by Wooper"));
    expect(headButtons(d2)).toEqual(["Leave out", "Edit", "Discard"]);

    fireEvent.click(await enabled(() => within(d2).getByRole("button", { name: "Leave out" })));
    await waitFor(() => expect(d2).toHaveTextContent("retry.rs:3 · left out"));
    expect(d2.querySelector(".w-thread-meta")?.textContent).toMatch(/· left out$/);
    await waitFor(() => expect(submitBar()).toHaveTextContent("1 included · 1 left out · 2 left out by Wooper"));

    fireEvent.click(await enabled(() => within(d2).getByRole("button", { name: "Include" })));
    fireEvent.click(await enabled(() => within(d2).getByRole("button", { name: "Edit" })));
    fireEvent.input(within(d2).getByRole("textbox", { name: "Comment" }), { target: { value: "**nit:** Derive `Debug`." } });
    fireEvent.click(within(d2).getByRole("button", { name: "Save" }));
    await waitFor(() => expect(d2).toHaveTextContent("Wooper's draft comment · nit · retry.rs:3 · included"));
    expect(changes(host)).toEqual([
      [RUN, "include", "d2"],
      [RUN, "leave-out", "d2"],
      [RUN, "include", "d2"],
      [RUN, "text", "d2", "**nit:** Derive `Debug`."],
    ]);
    // A nit leaves the run safe to approve, so the approval posts it with the finding.
    fireEvent.click(await enabled(() => within(submitBar()).getByRole("button", { name: "Submit review" })));
    await waitFor(() => expect(confirmSubmit).toHaveBeenCalled(), SLOW);
    expect(confirmed(confirmSubmit).comments).toEqual([
      { path: "src/retry.rs", line: 7, side: "RIGHT", body: "AI comment (vetted)\n\n**nit:** `2u64.pow` overflows after 64 attempts." },
      { path: "src/retry.rs", line: 3, side: "RIGHT", body: "AI comment (vetted)\n\n**nit:** Derive `Debug`." },
    ]);
  }, 30_000);

  it("makes an approval unsafe once included as a question, as a question finding does", async () => {
    const host = renderReview();
    await walkthrough();
    expect(screen.getByRole("region", { name: "Verdict" })).toHaveTextContent("Approve once CI passes");
    host.changeFromElsewhere(RUN, "include", "d1");
    await waitFor(() => expect(screen.getByRole("region", { name: "Verdict" })).toHaveTextContent("Approve once CI passes · has a question"));
    await toDiff();
    const bar = submitBar();
    expect(within(bar).getByRole("radio", { name: "Approve" })).toBeChecked();
    fireEvent.click(await enabled(() => within(bar).getByRole("button", { name: "Submit review" })));
    expect(await within(bar).findByText(/Wooper flagged a question on this PR: Five attempts could be a setting/)).toBeInTheDocument();
    expect(within(bar).getByRole("button", { name: "Approve anyway" })).toBeInTheDocument();
    expect(host.calls("submit")).toEqual([]);
    // Left out again, it argues for nothing.
    host.changeFromElsewhere(RUN, "leave-out", "d1");
    await waitFor(() => expect(bar).toHaveTextContent("1 included · 1 left out · 2 left out by Wooper"));
    expect(screen.queryByText("has a question", { exact: false })).not.toBeInTheDocument();
  }, 30_000);

  it("Discard takes it out of the review through wooper draft remove", async () => {
    const host = renderReview();
    await walkthrough();
    const d2 = await toDiff();
    fireEvent.click(within(d2).getByRole("button", { name: "Discard" }));
    expect(await screen.findByText("Discarded. The comment Wooper left out on retry.rs:3 is out of the review.")).toHaveAttribute("role", "status");
    expect(screen.queryByRole("region", { name: "Draft comment on retry.rs:3" })).not.toBeInTheDocument();
    expect(changes(host)).toEqual([[RUN, "remove", "d2"]]);
    expect(submitBar()).toHaveTextContent("1 included · 0 left out · 2 left out by Wooper");
  }, 30_000);

  it("counts as no draft comment at its place until the user includes or leaves it out, so the place still offers its suggested comment and Comment here", async () => {
    const { retryOverview } = await import("../fixtures");
    const overview = retryOverview();
    overview.places[1].suggested_comment = { body: "**question:** Why five attempts?", line: 2 };
    const host = openReview(RUN, { findings: findings(), overview });
    await walkthrough();
    press("j");
    expect(await within(panel()).findByRole("region", { name: "Draft comment on src/client.rs:2 in Places to look" }, SLOW)).toHaveTextContent("left out by Wooper");
    expect(await within(panel()).findByRole("region", { name: "Suggested comment on client.rs:2" }, SLOW)).toBeInTheDocument();
    expect(within(panel()).getByRole("button", { name: "Comment here" })).toBeInTheDocument();

    host.changeFromElsewhere(RUN, "include", "d1");
    await waitFor(() => expect(within(panel()).queryByRole("region", { name: /^Suggested comment on/ })).toBeNull(), SLOW);
    expect(within(panel()).queryByRole("button", { name: "Comment here" })).toBeNull();
    // Left out by the user, it is the user's draft, and still counts.
    host.changeFromElsewhere(RUN, "leave-out", "d1");
    await waitFor(
      () => expect(within(panel()).getByRole("region", { name: "Draft comment on src/client.rs:2 in Places to look" }).querySelector(".w-thread-meta")?.textContent).toMatch(/· left out$/),
      SLOW,
    );
    expect(within(panel()).queryByRole("region", { name: /^Suggested comment on/ })).toBeNull();
    expect(within(panel()).queryByRole("button", { name: "Comment here" })).toBeNull();
  }, 30_000);

  it("is found with ⌘F by its reason and its comment, under its line in the layer and among the other draft comments", async () => {
    renderReview();
    await walkthrough();
    await card("retry.rs:3");
    fireEvent.keyDown(document.body, { key: "f", metaKey: true });
    const find = screen.getByRole("search", { name: "Find in this review" });
    fireEvent.input(within(find).getByRole("textbox", { name: "Find in this review" }), { target: { value: "No caller prints it" } });
    await waitFor(() => expect(getStatus(find).textContent).toMatch(/^1 of 2/), SLOW);
    expect(document.querySelector("[data-find-current]")?.closest(".w-thread")).toHaveAttribute("data-draft-id", "d2");
    // And by its comment, which shows whole.
    fireEvent.input(within(find).getByRole("textbox", { name: "Find in this review" }), { target: { value: "could derive" } });
    await waitFor(() => expect(getStatus(find).textContent).toMatch(/^1 of 2/), SLOW);
    expect(document.querySelector("[data-find-current]")?.closest(".w-thread")).toHaveAttribute("data-draft-id", "d2");
  }, 30_000);
});

describe("a review from before Wooper read the candidates it left out", () => {
  it("shows its drafts and counts as before", async () => {
    const { dropped: _, ...old } = findings();
    openReview(RUN, { findings: old });
    await walkthrough();
    fireEvent.click(screen.getByRole("button", { name: "Diff" }));
    await card("retry.rs:7");
    expect(submitBar()).toHaveTextContent("1 included · 0 left out");
    expect(submitBar()).not.toHaveTextContent("by Wooper");
    expect(screen.queryByText(/couldn't read/)).not.toBeInTheDocument();
  }, 30_000);
});
