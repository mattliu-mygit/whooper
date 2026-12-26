import { screen, waitFor, within } from "@testing-library/dom";
import { describe, expect, it, vi, type Mock } from "vitest";
import { NAME_RUN, RETRY_RUN, retryOverview, retryOverviewWithExtras } from "../fixtures";
import type { Finding, FindingsResult, Review } from "../protocol";
import { countedDrafts, safeToApprove } from "../store";
import { NO_EXPLAINER } from "./Explainer";
import { enabled, fireEvent, follows, openReview, press, sectionFold, SLOW, viewsButton, walkthrough } from "../test/review";
import { getStatus, findStatus } from "../test/status";

const RUN = RETRY_RUN;
const placeCard = () => document.querySelector<HTMLElement>(".place-card");
/** A draft comment's card under its line in the walkthrough's code or the Diff, not the same comment's card at its place in Places to look. */
const draftCard = (place: string) =>
  waitFor(() => {
    const card = screen.queryAllByRole("region", { name: `Draft comment on ${place}` })[0];
    if (!card) throw new Error(`no card for ${place} in the code yet`);
    return card;
  }, SLOW);
/** The buttons in a draft comment card's header row, in order. */
const headButtons = (card: HTMLElement) => [...card.querySelectorAll(".w-thread-head button")].map((button) => button.textContent);
/** The retry review's findings with `kind` for its one finding, which `where` may move. */
const findingsOf = (
  kind: Finding["kind"],
  verdict: FindingsResult["approval"]["verdict"] = "approve_once_ci_passes",
  where: Partial<Pick<Finding, "path" | "line" | "in_diff">> = {},
): FindingsResult => ({
  status: "reviewed",
  skip_reason: "",
  approval: { verdict, reason: "Small and tested." },
  findings: [{ id: "1", path: "src/retry.rs", line: 7, side: "RIGHT", in_diff: true, title: "The delay overflows", draft: "**question:** Does `2u64.pow` overflow?", kind, ...where }],
});
/** Types text in a box and leaves it, as the click on the next button does, which commits it. */
const typeAndLeave = (box: HTMLElement, text: string) => {
  fireEvent.input(box, { target: { value: text } });
  fireEvent.change(box, { target: { value: text } });
};
/** The request Prompting Time's confirmation showed for the first submit. */
const confirmed = (confirmSubmit: Mock) => {
  const shown = confirmSubmit.mock.calls[0][0] as string;
  return JSON.parse(shown.slice(shown.indexOf("{")));
};
/** What the list says once the retry review's approval posted. */
const APPROVED = "Approved example-org/widgets#131.";
const NOTHING_TO_SUBMIT = "Add a comment or a message to submit a comment review";
/** A place Wooper trimmed to the first change its lines reach, as wooper-show lists it. */
const TRIMMED = {
  action: "trimmed",
  item: "place",
  at: "places[1]",
  title: "Existing callers",
  reason: "its lines 82–98 span 2 changes in the diff (60–88 and 92–98), so the walkthrough shows 82–88",
};
const OUTSIDE_THE_CHANGE = "Some included comments sit on lines outside this PR's change. Leave them out or make the point in the review's message.";

/** follow-up.json of a follow-up review of the retry PR: the user posted 3 comments, the second with the author's reply. */
const FOLLOW_UP = {
  run_id: "20310726T020000Z-131",
  reviewed_head: "a".repeat(40),
  since_head: "a".repeat(40),
  head_sha: "b".repeat(40),
  review_url: "https://github.com/example-org/widgets/pull/131#pullrequestreview-7",
  message: "",
  comments: [
    { id: "c1", url: "https://github.com/example-org/widgets/pull/131#discussion_r70", path: "src/retry.rs", line: 7, body: "AI comment (vetted)\n\n**issue:** The delay overflows past 63 tries.", replies: [] },
    { id: "c2", url: "https://github.com/example-org/widgets/pull/131#discussion_r71", path: "src/retry.rs", line: 9, body: "**question:** Why 5 tries?", replies: [{ author: "alice", created_at: "2031-07-27T01:00:00Z", body: "The upload SLO allows 5.", url: null }] },
    { id: "c3", url: null, path: "src/client.rs", line: 3, body: "**nit:** Typo in `sned`.", replies: [] },
  ],
};

/** The reply a follow-up drafted in the thread of the user's comment c1. */
const REPLY = {
  id: "reply-c1",
  kind: "thread_reply" as "thread_reply" | "retraction",
  comment: "c1",
  github_id: 70,
  url: "https://github.com/example-org/widgets/pull/131#discussion_r70",
  path: "src/retry.rs",
  line: 7,
  title: "a reply in the thread of your comment c1",
  body: "**issue:** `retry.rs:9` still overflows.",
};

describe("a follow-up review's walkthrough", () => {
  it("opens with Your comments under the verdict: how many the author addressed, and each comment's status, evidence, and thread", async () => {
    const overview = {
      ...retryOverview(),
      follow_up: {
        summary: "Fixed the overflow and answered the question about tries; the typo is still there.",
        comments: [
          { id: "c1", summary: "The delay overflows past 63 tries", status: "fixed" as const, evidence: "`delay` now saturates at 30 s.", path: "src/retry.rs", line: 8 },
          { id: "c2", summary: "Why 5 tries", status: "answered" as const, evidence: "alice: \"The upload SLO allows 5.\"" },
        ],
      },
    };
    const openUrl = vi.fn();
    renderReview({ overview, follow_up: FOLLOW_UP }, { openUrl });
    await walkthrough();
    const section = document.querySelector<HTMLElement>('[data-part="your-comments"]')!;
    expect(section).not.toBeNull();
    expect(follows(document.querySelector('[data-part="verdict"]')!, section)).toBe(true);
    expect(follows(section, document.querySelector('[data-part="description"]')!)).toBe(true);
    expect(sectionFold("your-comments")).toHaveTextContent("Your comments 2 of 3 addressed");
    expect(section).toHaveTextContent("Fixed the overflow and answered the question about tries; the typo is still there.");
    const items = [...section.querySelectorAll("li")];
    // What still waits on the author comes first.
    expect(items.map((item) => item.querySelector(".walk-comment-status")?.textContent)).toEqual(["Not checked", "Fixed", "Answered"]);
    expect(items[1]).toHaveTextContent("The delay overflows past 63 tries · Thread");
    expect(items[1]).toHaveTextContent("src/retry.rs:8 · delay now saturates at 30 s.");
    // A comment the follow-up said nothing of shows its own first line, and one with no link no Thread.
    expect(items[0]).toHaveTextContent("**nit:** Typo in sned.");
    expect(within(items[0]).queryByRole("link")).toBeNull();
    fireEvent.click(within(items[2]).getByRole("link", { name: "Thread" }));
    await waitFor(() => expect(openUrl).toHaveBeenCalledWith("https://github.com/example-org/widgets/pull/131#discussion_r71"));
    expect(screen.getByRole("navigation", { name: "Walkthrough" })).toHaveTextContent("Your comments");
  }, 30_000);

  it("of local work calls the section Earlier findings, names each finding by its title, and says a wrong one was wrong", async () => {
    const item = (id: string, round: number, path: string, line: number, title: string) => ({
      id, round, kind: "comment" as const, github_id: null, url: null, path, line, title, body: `**bug:** ${title}.`, replies: [], finding_id: "1", run_id: "20310726T020000Z-local",
    });
    const followUp = {
      run_id: "20310726T020000Z-local", reviewed_head: "a".repeat(40), since_head: "a".repeat(40), head_sha: "b".repeat(40), review_url: null, message: "", local: true,
      rounds: [{ round: 1, review_id: null, url: null, submitted_at: null, commit: "a".repeat(40) }],
      items: [item("r1-c1", 1, "src/retry.rs", 7, "The delay overflows"), item("r1-c2", 1, "src/client.rs", 3, "sned is a typo"), item("r1-c3", 1, "src/retry.rs", 9, "Five tries is too many")],
    };
    const overview = {
      ...retryOverview(),
      follow_up: {
        summary: "Fixed the overflow; the tries finding was wrong.",
        comments: [
          { id: "r1-c1", summary: "The delay overflows", status: "fixed" as const, evidence: "`delay` now saturates." },
          { id: "r1-c3", summary: "Five tries is too many", status: "doesnt_hold" as const, evidence: "The SLO asks for 5." },
        ],
      },
    };
    renderReview({ overview, follow_up: followUp });
    await walkthrough();
    expect(sectionFold("your-comments")).toHaveTextContent("Earlier findings 1 of 2 addressed");
    expect(screen.getByRole("navigation", { name: "Walkthrough" })).toHaveTextContent("Earlier findings");
    const items = [...document.querySelectorAll<HTMLElement>('[data-part="your-comments"] li')];
    expect(items.map((li) => li.querySelector(".walk-comment-status")?.textContent)).toEqual(["Not checked", "Fixed", "Finding was wrong"]);
    // A finding the follow-up said nothing of shows its title, with no link to a thread.
    expect(items[0]).toHaveTextContent("sned is a typo");
    expect(within(items[0]).queryByRole("link")).toBeNull();
  }, 30_000);

  it("says which fixes and answers don't hold and why, with the reply drafted in each thread to include, edit, or discard", async () => {
    const overview = {
      ...retryOverview(),
      follow_up: {
        summary: "The overflow fix and the answer about tries don't hold; the typo is fixed.",
        comments: [
          { id: "c1", summary: "The delay overflows past 63 tries", status: "fixed_incorrectly" as const, evidence: "`delay` saturates at 30 s.", problem: "`retry.rs:9` still multiplies before the check.", path: "src/retry.rs", line: 8 },
          { id: "c2", summary: "Why 5 tries", status: "answer_wrong" as const, evidence: "alice: \"The upload SLO allows 5.\"", problem: "The SLO allows 3." },
          { id: "c3", summary: "Typo in sned", status: "fixed" as const, evidence: "`client.rs:3` says send." },
        ],
      },
    };
    const findings: FindingsResult = { ...findingsOf("nit"), thread_replies: [REPLY] };
    renderReview({ overview, follow_up: FOLLOW_UP, findings });
    await walkthrough();
    expect(sectionFold("your-comments")).toHaveTextContent("Your comments 1 of 3 addressed · 2 don't hold");
    const section = document.querySelector<HTMLElement>('[data-part="your-comments"]')!;
    const items = [...section.querySelectorAll<HTMLElement>(":scope ul > li")];
    expect(items.map((item) => item.querySelector(".walk-comment-status")?.textContent)).toEqual(["Fix doesn't hold", "Answer doesn't hold", "Fixed"]);
    expect(items.map((item) => item.dataset.status)).toEqual(["fixed_incorrectly", "answer_wrong", "fixed"]);
    expect(items[0]).toHaveTextContent("What's still wrong: retry.rs:9 still multiplies before the check.");
    expect(items[1]).toHaveTextContent("What's still wrong: The SLO allows 3.");
    expect(items[2].querySelector(".walk-comment-problem")).toBeNull();
    // The reply drafted in c1's thread shows under c1, included; c2 has none.
    const card = within(items[0]).getByRole("region", { name: "Draft reply to your comment c1" });
    expect(card).toHaveTextContent("Draft reply in this thread · included");
    expect(card).toHaveTextContent("issue: retry.rs:9 still overflows.");
    expect(within(items[1]).queryByRole("region")).toBeNull();

    fireEvent.click(await enabled(() => within(card).getByRole("button", { name: "Leave out" })));
    await waitFor(() => expect(card).toHaveTextContent("Draft reply in this thread · left out"));
    fireEvent.click(await enabled(() => within(card).getByRole("button", { name: "Include" })));
    await waitFor(() => expect(card).toHaveTextContent("Draft reply in this thread · included"));
    fireEvent.click(await enabled(() => within(card).getByRole("button", { name: "Edit" })));
    fireEvent.input(within(card).getByRole("textbox", { name: "Reply" }), { target: { value: "**question:** Did you run the overflow test?" } });
    fireEvent.click(within(card).getByRole("button", { name: "Save" }));
    await waitFor(() => expect(card).toHaveTextContent("question: Did you run the overflow test?"));
    fireEvent.click(await enabled(() => within(card).getByRole("button", { name: "Discard" })));
    await waitFor(() => expect(within(items[0]).queryByRole("region", { name: "Draft reply to your comment c1" })).toBeNull());
  }, 30_000);

  it("shows a comment the follow-up found wrong with the retraction Wooper drafted in its thread, which counts for nothing to address", async () => {
    const overview = {
      ...retryOverview(),
      follow_up: {
        summary: "Comment c1 was wrong: the delay already saturates.",
        comments: [
          { id: "c1", summary: "The delay overflows past 63 tries", status: "doesnt_hold" as const, evidence: "`delay` saturates at 30 s since the base commit.", path: "src/retry.rs", line: 8 },
          { id: "c2", summary: "Why 5 tries", status: "answered" as const, evidence: "alice: \"The upload SLO allows 5.\"" },
          { id: "c3", summary: "Typo in sned", status: "fixed" as const, evidence: "`client.rs:3` says send." },
        ],
      },
    };
    const retraction = { ...REPLY, id: "retract-c1", kind: "retraction" as const, title: "a retraction of your comment c1", body: "Retracting this: `delay` saturates at 30 s since the base commit." };
    renderReview({ overview, follow_up: FOLLOW_UP, findings: { ...findingsOf("nit"), thread_replies: [retraction] } });
    await walkthrough();
    expect(sectionFold("your-comments")).toHaveTextContent("Your comments 2 of 2 addressed");
    const section = document.querySelector<HTMLElement>('[data-part="your-comments"]')!;
    const items = [...section.querySelectorAll<HTMLElement>(":scope ul > li")];
    const wrong = items.find((item) => item.dataset.status === "doesnt_hold")!;
    expect(wrong.querySelector(".walk-comment-status")).toHaveTextContent("Comment was wrong");
    const card = within(wrong).getByRole("region", { name: "Draft reply to your comment c1" });
    expect(card).toHaveTextContent("Draft retraction in this thread, which resolves it · included");
    expect(card).toHaveTextContent("Retracting this: delay saturates at 30 s since the base commit.");
    fireEvent.click(await enabled(() => within(card).getByRole("button", { name: "Leave out" })));
    await waitFor(() => expect(card).toHaveTextContent("Draft retraction in this thread, which resolves it · left out"));
  }, 30_000);

  it("shows the review message first in Your comments, counts it unless it asks nothing, and its drafted reply quotes it", async () => {
    const followUp = {
      ...FOLLOW_UP,
      message: "Did you consider a batch route?",
      review_message: { id: "m" as const, url: FOLLOW_UP.review_url, body: "Did you consider a batch route?", replies: [], body_changed: false },
    };
    const overview = (status: "open" | "no_ask") => ({
      ...retryOverview(),
      follow_up: {
        summary: "Fixed all 3 comments; the design question in the message is still open.",
        comments: [
          { id: "m", summary: "Consider a batch route instead of the queue", status, evidence: "No one answered it in the PR's conversation." },
          { id: "c1", summary: "The delay overflows past 63 tries", status: "fixed" as const, evidence: "`delay` saturates." },
          { id: "c2", summary: "Why 5 tries", status: "answered" as const, evidence: "alice answered." },
          { id: "c3", summary: "Typo in sned", status: "fixed" as const, evidence: "`client.rs:3` says send." },
        ],
      },
    });
    const reply = { id: "reply-m", kind: "thread_reply" as const, comment: "m", github_id: null, url: FOLLOW_UP.review_url, path: null, line: null, title: "a comment on the PR that answers your review message", body: "**question:** Did you weigh the batch route?", quote: "Did you consider a batch route?" };
    const openUrl = vi.fn();
    const findings: FindingsResult = { ...findingsOf("nit"), thread_replies: [reply] };
    renderReview({ overview: overview("open"), follow_up: followUp, findings }, { openUrl });
    await walkthrough();
    expect(sectionFold("your-comments")).toHaveTextContent("Your comments 3 of 4 addressed · review message still open");
    const section = document.querySelector<HTMLElement>('[data-part="your-comments"]')!;
    const items = [...section.querySelectorAll<HTMLElement>(":scope ul > li")];
    expect(items.map((item) => item.querySelector(".walk-comment-status")?.textContent)).toEqual(["Still open", "Fixed", "Answered", "Fixed"]);
    expect(items[0]).toHaveTextContent("Still open Review message: Consider a batch route instead of the queue · Review");
    expect(items[0]).toHaveTextContent("No one answered it in the PR's conversation.");
    const card = within(items[0]).getByRole("region", { name: "Draft reply to your review message" });
    expect(card).toHaveTextContent("Draft comment on the PR, quoting your message · included");
    fireEvent.click(within(items[0]).getByRole("link", { name: "Review" }));
    await waitFor(() => expect(openUrl).toHaveBeenCalledWith(FOLLOW_UP.review_url));
  }, 30_000);

  it("leaves a review message that asks nothing out of the count", async () => {
    const followUp = { ...FOLLOW_UP, message: "Thanks!", review_message: { id: "m" as const, url: null, body: "Thanks!", replies: [] } };
    const overview = {
      ...retryOverview(),
      follow_up: {
        summary: "Fixed one.",
        comments: [
          { id: "m", summary: "Thanks", status: "no_ask" as const, evidence: "The message asks nothing." },
          { id: "c1", summary: "The delay overflows past 63 tries", status: "fixed" as const, evidence: "`delay` saturates." },
        ],
      },
    };
    renderReview({ overview, follow_up: followUp });
    await walkthrough();
    expect(sectionFold("your-comments")).toHaveTextContent("Your comments 1 of 3 addressed");
    const items = [...document.querySelectorAll<HTMLElement>('[data-part="your-comments"] ul > li')];
    expect(items.map((item) => item.querySelector(".walk-comment-status")?.textContent)).toEqual(["Not checked", "Not checked", "No ask", "Fixed"]);
  }, 30_000);

  it("lists every round's comments, those still open first, names an earlier round's open ones in the count, and folds the settled ones", async () => {
    const url = (id: number) => `https://github.com/example-org/widgets/pull/131#discussion_r${id}`;
    const item = (id: string, round: number, githubId: number, path: string, body: string) =>
      ({ id, round, kind: "comment" as const, github_id: githubId, url: url(githubId), path, line: 7, body, replies: [] });
    const followUp = {
      ...FOLLOW_UP,
      comments: undefined,
      rounds: [
        { round: 1, review_id: 7, url: null, submitted_at: "2031-07-26T01:00:00Z", commit: "a".repeat(40) },
        { round: 2, review_id: 12, url: null, submitted_at: "2031-07-28T01:00:00Z", commit: "c".repeat(40) },
      ],
      items: [
        { ...item("r1-c1", 1, 70, "src/retry.rs", "**issue:** The delay overflows."), resolved: true },
        {
          ...item("r1-c2", 1, 71, "src/client.rs", "**nit:** Typo in `sned`."),
          settled: true,
          earlier: { status: "fixed" as const, summary: "Typo in sned", evidence: "`client.rs:3` says send.", path: "src/client.rs", line: 3, run_id: "20310727T020000Z-131", head: "b".repeat(40) },
        },
        { id: "r2-m", round: 2, kind: "message" as const, github_id: 12, url: FOLLOW_UP.review_url, body: "Please look at my other threads too.", replies: [] },
        item("r2-c1", 2, 120, "src/retry.rs", "**question:** Why 5 tries?"),
      ],
    };
    const overview = {
      ...retryOverview(),
      follow_up: {
        summary: "Answered round 2's question; round 1's overflow is still open.",
        comments: [
          { id: "r2-m", summary: "Look at the other threads", status: "open" as const, evidence: "No one answered." },
          { id: "r2-c1", summary: "Why 5 tries", status: "answered" as const, evidence: "alice answered." },
          { id: "r1-c1", summary: "The delay overflows", status: "open" as const, evidence: "`retry.rs:9` still multiplies first.", path: "src/retry.rs", line: 9 },
        ],
      },
    };
    const reply = { id: "reply-r1-c1", kind: "thread_reply" as const, comment: "r1-c1", github_id: 70, url: url(70), path: "src/retry.rs", line: 7, title: "a reply in the thread of your round 1 comment c1", body: "**issue:** Still overflows." };
    renderReview({ overview, follow_up: followUp, findings: { ...findingsOf("nit"), thread_replies: [reply] } });
    await walkthrough();
    expect(sectionFold("your-comments")).toHaveTextContent(
      "Your comments 2 of 4 addressed · 1 from round 1 still open · 1 resolved on GitHub but not fixed · review message still open",
    );
    const section = document.querySelector<HTMLElement>('[data-part="your-comments"]')!;
    const checked = [...section.querySelector("ul.walk-your-comments")!.querySelectorAll<HTMLElement>(":scope > li")];
    expect(checked.map((li) => li.querySelector("p")?.textContent?.replace(/ · (Thread|Review)$/, ""))).toEqual([
      "Still open Round 2 · Review message: Look at the other threads",
      "Still open Round 1 · Resolved on GitHub, but not fixed · The delay overflows",
      "Answered Round 2 · Why 5 tries",
    ]);
    expect(within(checked[1]).getByRole("region", { name: "Draft reply to your round 1 comment c1" })).toHaveTextContent("Draft reply in this thread · included");
    // The settled comment is folded under one line, with when it was checked.
    const fold = section.querySelector<HTMLDetailsElement>("details.walk-settled")!;
    expect(fold.open).toBe(false);
    expect(fold.querySelector("summary")).toHaveTextContent("Settled earlier · 1");
    const settled = fold.querySelector<HTMLElement>("li")!;
    expect(settled).toHaveTextContent("Fixed Round 1 · Typo in sned · Thread");
    expect(settled).toHaveTextContent("Checked 2031-07-27 · src/client.rs:3 · client.rs:3 says send.");
  }, 30_000);

  it("counts an included thread reply against approving, as a finding that is no nit", () => {
    const findings: FindingsResult = { ...findingsOf("nit"), thread_replies: [REPLY] };
    const review = (choice: { included: boolean; text?: string }) =>
      ({ findings, drafts: { event: "APPROVE", message: "", findings: { 1: { included: true }, [REPLY.id]: choice } } }) as unknown as Review;
    expect(countedDrafts(review({ included: true })).map((f) => f.kind)).toEqual(["caller_visible_bug"]);
    expect(safeToApprove({ safe_to_approve: true }, review({ included: true }))).toBe(false);
    expect(safeToApprove({ safe_to_approve: true }, review({ included: true, text: "**nit:** Small." }))).toBe(true);
    expect(safeToApprove({ safe_to_approve: true }, review({ included: false }))).toBe(true);
  });

  it("leaves Your comments out of a review that is no follow-up", async () => {
    renderReview();
    await walkthrough();
    expect(document.querySelector('[data-part="your-comments"]')).toBeNull();
    expect(screen.getByRole("navigation", { name: "Walkthrough" })).not.toHaveTextContent("Your comments");
  }, 30_000);
});

describe("a review's walkthrough", () => {
  it("opens on the walkthrough with its navigator, headed by the verdict, and Diff shows the diff under the same top", async () => {
    renderReview();
    await walkthrough();
    const verdict = screen.getByRole("region", { name: "Verdict" });
    expect(verdict).toHaveAttribute("data-tone", "success");
    expect(verdict).toHaveTextContent("Approve once CI passes");
    expect(verdict).toHaveTextContent("The policy is small and its tests pass.");
    expect(verdict).toHaveTextContent("Review 1 · 2252c0f · 1 draft comment");
    expect(await screen.findByRole("button", { name: "Walkthrough" }, SLOW)).toHaveAttribute("aria-pressed", "true");
    expect(screen.queryByRole("region", { name: "Submit review" })).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Diff" }));
    expect(screen.queryByRole("navigation", { name: "Walkthrough" })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Diff" })).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByRole("region", { name: "Submit review" })).toBeInTheDocument();
    expect(screen.getByRole("region", { name: "Verdict" })).toHaveTextContent("Approve once CI passes");
    // The banner says Wooper's reason, so the diff's own line for it goes.
    expect(document.querySelector(".w-summary")).toBeNull();
  }, 30_000);

  it("tints the verdict orange for a review that needs a look, and says why one that says approve isn't safe to approve", async () => {
    renderReview({ findings: findingsOf("question", "look_first") });
    await walkthrough();
    expect(screen.getByRole("region", { name: "Verdict" })).toHaveAttribute("data-tone", "attention");
    expect(screen.getByRole("region", { name: "Verdict" })).toHaveTextContent("Look first");
  }, 30_000);

  it("says why a review that says approve once CI passes isn't safe to approve", async () => {
    renderReview({ findings: findingsOf("question") });
    await walkthrough();
    expect(screen.getByRole("region", { name: "Verdict" })).toHaveAttribute("data-tone", "attention");
    expect(screen.getByRole("region", { name: "Verdict" })).toHaveTextContent("Approve once CI passes · has a question");
  }, 30_000);

  it("says the commits since the review in one folded line, and × hides it for this version of the pull request, with Undo", async () => {
    renderReview();
    await walkthrough();
    const line = await screen.findByRole("button", { name: /^2 new commits since this review/ }, SLOW);
    // The since notice says it, so the header's banner doesn't.
    expect(screen.queryByText("New commits since this review")).not.toBeInTheDocument();
    expect(line).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByText("client: log each retry")).not.toBeInTheDocument();
    fireEvent.click(line);
    expect(line).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByText("client: log each retry")).toBeInTheDocument();
    expect(screen.getByText(/You haven't opened this pull request's review before\. The review read 2252c0f; none of these commits\./)).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Hide until the pull request gets new commits" }));
    expect(screen.queryByRole("region", { name: "Changes since you last looked" })).not.toBeInTheDocument();
    const hidden = getStatus();
    expect(screen.getByText("Hidden until the pull request gets new commits.")).toBeInTheDocument();
    fireEvent.click(within(hidden).getByRole("button", { name: "Undo" }));
    expect(screen.getByRole("region", { name: "Changes since you last looked" })).toBeInTheDocument();
  }, 30_000);

  it("keeps the since notice hidden for the same version of the pull request while the page stays loaded", async () => {
    const host = renderReview();
    await walkthrough();
    fireEvent.click(await screen.findByRole("button", { name: "Hide until the pull request gets new commits" }, SLOW));
    host.open("/");
    await screen.findByRole("heading", { name: "Reviews" });
    host.open(`/reviews/${RUN}`);
    await walkthrough();
    await screen.findByRole("button", { name: "Walkthrough" }, SLOW);
    expect(screen.queryByRole("region", { name: "Changes since you last looked" })).not.toBeInTheDocument();
    expect(screen.queryByText("Hidden until the pull request gets new commits.")).not.toBeInTheDocument();
  }, 30_000);

  it("opens a place from the navigator in the code below with its reason, which Esc closes", async () => {
    renderReview();
    const nav = await walkthrough();
    fireEvent.click(within(nav).getByRole("button", { name: /^2Five attempts, not three/ }));
    expect(within(nav).getByRole("button", { name: /^2Five attempts, not three/ })).toHaveAttribute("aria-current", "true");
    await waitFor(() => expect(placeCard()).toHaveTextContent("Uploads now try twice more."), SLOW);
    // A review from before does, risk, and check shows the place's reason.
    expect(placeCard()!.querySelector(".place-reason")).toHaveTextContent(/^Uploads now try twice more\.$/);
    expect(placeCard()!.querySelector(".place-risk")).toBeNull();
    expect(placeCard()).toHaveTextContent("Ran it · ran the client tests");
    // The navigator's click selects the same place in Places to look.
    expect(screen.getByRole("tab", { name: /^2Five attempts, not three/ })).toHaveAttribute("aria-selected", "true");
    // The first place says what this part is and what the PR changes, then what could go wrong and
    // what to check, each led by its label.
    fireEvent.click(within(nav).getByRole("button", { name: /^1The delay doubles without a cap/ }));
    await waitFor(() => expect(placeCard()).toHaveTextContent("After 20 attempts the delay is hours."), SLOW);
    expect([...placeCard()!.querySelectorAll("p:not(.place-card-head):not(.place-evidence)")].map((line) => line.textContent)).toEqual([
      "The upload client asks RetryPolicy how long to wait before it retries a failed upload. Waits twice as long before each retry of an upload.",
      "What could go wrong: After 20 attempts the delay is hours.",
      "What to check: Does delay stop growing before the upload's timeout?",
    ]);
    expect(placeCard()!.querySelector(".place-reason")).toBeNull();
    press("Escape");
    expect(placeCard()).toBeNull();
  }, 30_000);

  it("draws the calls before and after, struck where removed, and a call opens its line in the code", async () => {
    const scrolled = vi.fn();
    Element.prototype.scrollIntoView = function (this: Element) {
      scrolled(this.getAttribute("data-column-number"));
    };
    try {
      renderReview();
      await walkthrough();
      expect(screen.getByRole("group", { name: "A failed upload: calls before and after this change" })).toBeInTheDocument();
      expect(screen.getByRole("button", { name: "client to server: try_once, removed" })).toHaveAttribute("data-status", "removed");
      expect(screen.getByRole("button", { name: "policy to policy: sleep(0), now delay(n), changed" })).toBeInTheDocument();
      fireEvent.click(screen.getByRole("button", { name: "client to policy: retry, new" }));
      await waitFor(() => expect(scrolled).toHaveBeenCalledWith("3"), SLOW);
    } finally {
      // @ts-expect-error jsdom has no scrollIntoView; the test put one in for itself.
      delete Element.prototype.scrollIntoView;
    }
  }, 30_000);

  it("folds a layer you mark read to one line, and opens it again on a click", async () => {
    renderReview();
    await walkthrough();
    const layer = screen.getByRole("region", { name: "Layer 1: The retry policy" });
    fireEvent.click(within(layer).getByRole("button", { name: "Mark layer 1 read" }));
    const folded = within(layer).getByRole("button", { expanded: false });
    expect(folded).toHaveTextContent("The retry policy");
    expect(folded).toHaveTextContent("1 file · read");
    expect(screen.getByRole("button", { name: "Layer 1 read" })).toHaveAttribute("aria-pressed", "true");
    fireEvent.click(folded);
    expect(within(layer).getByRole("button", { name: "Layer 1 read · undo" })).toBeInTheDocument();
  }, 30_000);

  it("shows a file that two layers hold in each, counts it once, marks each layer read on its own, and shows its draft comment and a place's reason once", async () => {
    const { retryOverview } = await import("../fixtures");
    const overview = retryOverview();
    // Layer 3 shows src/retry.rs's lines 6–8 again, which layer 1 shows too, with the draft comment on line 7 and place 1's lines.
    overview.layers.push({ id: "l3", title: "The delay, again", intent: "The delay, read with its caller.", read_hint: "read", ranges: [{ path: "src/retry.rs", start_line: 6, end_line: 8 }] });
    renderReview({ overview });
    const nav = await walkthrough();
    const layer = (n: number) => screen.getByRole("region", { name: new RegExp(`^Layer ${n}: `) });
    const navHeading = () => [...nav.querySelectorAll(".walk-nav-heading")].find((heading) => heading.textContent!.startsWith("Layers"));
    // Each file counts once in the section's title; each layer counts the files it shows.
    fireEvent.click(sectionFold("layers"));
    expect(sectionFold("layers")).toHaveTextContent(/^The change, layer by layer 2 files in 3 layers · 0 read$/);
    fireEvent.click(sectionFold("layers"));
    expect(navHeading()).toHaveTextContent("Layers 0 of 3 read");
    expect(within(nav).getByRole("button", { name: /^3 · The delay, again/ })).toHaveTextContent("1 file");
    // Both layers draw the file's code, and the draft comment on line 7 shows once, in layer 1.
    await waitFor(() => {
      for (const n of [1, 3]) expect(layer(n).querySelector("diffs-container")?.shadowRoot?.querySelector("[data-line]")).toBeTruthy();
    }, SLOW);
    await draftCard("retry.rs:7");
    const cards = () => screen.getAllByRole("region", { name: "Draft comment on retry.rs:7" });
    expect(cards()).toHaveLength(1);
    expect(layer(1)).toContainElement(cards()[0]);
    // Place 1's reason opens once, in layer 1, though layer 3 shows its lines too.
    fireEvent.click(within(nav).getByRole("button", { name: /^1The delay doubles/ }));
    await waitFor(() => expect(layer(1).querySelector(".place-card")).not.toBeNull(), SLOW);
    expect(document.querySelectorAll(".walk-layers .place-card")).toHaveLength(1);
    // Marking layer 3 read folds only layer 3.
    fireEvent.click(within(layer(3)).getByRole("button", { name: "Mark layer 3 read" }));
    expect(within(layer(3)).getByRole("button", { expanded: false })).toHaveTextContent("1 file · read");
    expect(layer(1)).not.toHaveAttribute("data-folded");
    expect(navHeading()).toHaveTextContent("Layers 1 of 3 read");
    expect(screen.getByRole("button", { name: "Layer 1 read" })).toHaveAttribute("aria-pressed", "false");
    expect(cards()).toHaveLength(1);
    // The Diff lists each file once.
    fireEvent.click(screen.getByRole("button", { name: "Diff" }));
    expect(screen.getAllByRole("button", { name: /retry\.rs/ })).toHaveLength(1);
  }, 30_000);

  it("starts a layer Wooper says to skip folded", async () => {
    const { retryOverview } = await import("../fixtures");
    const overview = retryOverview();
    overview.layers[1].read_hint = "skip";
    renderReview({ overview });
    await walkthrough();
    const layer = screen.getByRole("region", { name: "Layer 2: The client uses it" });
    expect(within(layer).getByRole("button", { expanded: false })).toHaveTextContent("1 file · skip");
  }, 30_000);

  it("folds what Wooper checked and didn't behind its title, which says how many, and shows the files that usually change with these", async () => {
    renderReview();
    await walkthrough();
    const section = screen.getByRole("region", { name: "What Wooper checked and didn't" });
    const fold = within(section).getByRole("button", { name: "What Wooper checked and didn't Checked 1 thing · 1 not checked" });
    expect(screen.getByRole("heading", { name: "What Wooper checked and didn't Checked 1 thing · 1 not checked" })).toContainElement(fold);
    expect(fold).toHaveAttribute("aria-expanded", "false");
    const list = document.getElementById(fold.getAttribute("aria-controls")!)!;
    expect(list).toContainElement(screen.getByText("Ran the client tests at head and base"));
    // jsdom hides a hidden element even under a display rule; npm run check:webkit checks the folded list takes no room.
    expect(list).not.toBeVisible();
    // The files that usually change with these stay out of the fold: that view's summary shows where its question comes up.
    expect(screen.getByLabelText("Files that usually change with these")).toHaveTextContent("src/server.rs changed with client.rs in 80% of 10 commits");
    expect(screen.getByLabelText("Files that usually change with these")).toBeVisible();

    fireEvent.click(fold);
    expect(fold).toHaveAttribute("aria-expanded", "true");
    expect(list).toBeVisible();
    expect(screen.getByText("Ran the client tests at head and base")).toBeVisible();
    expect(screen.getByText("Didn't run the upload integration suite")).toBeVisible();
    fireEvent.click(fold);
    expect(fold).toHaveAttribute("aria-expanded", "false");
    expect(list).not.toBeVisible();

    // A native button, so Enter and Space open and fold it; npm run check:webkit presses them in WebKit.
    expect(fold.tagName).toBe("BUTTON");
    expect(fold).toHaveAttribute("type", "button");
    fold.focus();
    expect(fold).toHaveFocus();
  }, 30_000);

  it("keeps what Wooper checked and didn't open or folded for every review while the page stays loaded", async () => {
    const host = renderReview();
    await walkthrough();
    const fold = () => screen.getByRole("button", { name: /^What Wooper checked and didn't/ });
    fireEvent.click(fold());
    expect(fold()).toHaveAttribute("aria-expanded", "true");
    host.open(`/reviews/${NAME_RUN}`);
    await waitFor(() => expect(fold()).toHaveTextContent(/Checked \d+ things? · \d+ not checked$/), SLOW);
    await waitFor(() => expect(screen.getByRole("region", { name: "Verdict" })).not.toHaveTextContent("Review 1 · 2252c0f"), SLOW);
    expect(fold()).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByText(/^go test -race \.\/internal\/projects -run/)).toBeVisible();
    fireEvent.click(fold());
    host.open(`/reviews/${RUN}`);
    await waitFor(() => expect(screen.getByRole("region", { name: "Verdict" })).toHaveTextContent("Review 1 · 2252c0f"), SLOW);
    expect(fold()).toHaveAttribute("aria-expanded", "false");
    expect(screen.getByText("Ran the client tests at head and base")).not.toBeVisible();
  }, 30_000);

  it("shows Wooper's draft comment under its line with its actions, saying whether it is included", async () => {
    renderReview();
    await walkthrough();
    const card = await draftCard("retry.rs:7");
    expect(card).toHaveTextContent("Wooper's draft comment · nit · retry.rs:7 · included");
    for (const name of ["Leave out", "Edit"]) expect(within(card).getByRole("button", { name })).toBeEnabled();
    expect(within(card).queryByRole("button", { name: "Discard" })).not.toBeInTheDocument();
    // Edit sits beside Leave out in the header, not under the comment.
    expect(headButtons(card)).toEqual(["Leave out", "Edit"]);
    expect(within(card).getAllByRole("button").map((button) => button.textContent)).toEqual(["Leave out", "Edit"]);
  }, 30_000);

  it("leaves Wooper's draft comment out from its card and includes it again, which the decision bar and the Diff show", async () => {
    const waiting: Array<() => void> = [];
    const release = async () => {
      await waitFor(() => expect(waiting).toHaveLength(1));
      waiting.shift()!();
    };
    const host = renderReview({}, { wait: (action, args) => (action === "draft" && args.length > 1 ? new Promise<void>((resolve) => waiting.push(resolve)) : undefined) });
    await walkthrough();
    const card = await draftCard("retry.rs:7");
    fireEvent.click(within(card).getByRole("button", { name: "Leave out" }));
    expect(getStatus(card)).toHaveTextContent("Leaving out…");
    expect(card).toHaveClass("w-thread-folded");
    await release();
    expect(await within(card).findByText("Left out.")).toBeInTheDocument();
    // Folded, the card offers Include alone: Edit returns with the comment.
    expect(headButtons(card)).toEqual(["Include"]);
    fireEvent.click(screen.getByRole("button", { name: /^Decide / }));
    await waitFor(() => expect(screen.getByRole("group", { name: "Your decision" })).toHaveTextContent("1 draft comment: 0 included · 1 left out"));

    fireEvent.click(screen.getByRole("button", { name: "Diff" }));
    expect(await draftCard("retry.rs:7")).toHaveTextContent("· left out");
    expect(screen.getByRole("region", { name: "Submit review" })).toHaveTextContent("0 included · 1 left out");
    fireEvent.click(screen.getByRole("button", { name: "Walkthrough" }));

    const back = await draftCard("retry.rs:7");
    fireEvent.click(within(back).getByRole("button", { name: "Include" }));
    await release();
    expect(await within(back).findByText("Included.")).toBeInTheDocument();
    await waitFor(() => expect(screen.getByRole("group", { name: "Your decision" })).toHaveTextContent("1 draft comment: 1 included · 0 left out"));
    expect(host.calls("draft").filter((args) => args.length > 1)).toEqual([
      [RUN, "leave-out", "1"],
      [RUN, "include", "1"],
    ]);
  }, 30_000);

  it("edits Wooper's draft comment in its card, where Esc cancels and ⌘↵ saves, and the Diff shows the saved text", async () => {
    const host = renderReview();
    await walkthrough();
    const card = await draftCard("retry.rs:7");
    fireEvent.click(within(card).getByRole("button", { name: "Edit" }));
    const editor = within(card).getByRole("textbox", { name: "Comment" });
    fireEvent.input(editor, { target: { value: "**nit:** not this" } });
    fireEvent.keyDown(editor, { key: "Escape" });
    expect(within(card).queryByRole("textbox", { name: "Comment" })).not.toBeInTheDocument();

    fireEvent.click(within(card).getByRole("button", { name: "Edit" }));
    const suggestion = "**nit:** Cap the delay.\n\n```suggestion\n        2u64.saturating_pow(n)\n```";
    fireEvent.input(within(card).getByRole("textbox", { name: "Comment" }), { target: { value: suggestion } });
    // A drafts change from elsewhere keeps the card and its half-typed text.
    const reads = host.calls("draft").length;
    host.changeFromElsewhere(RUN, "message", "From a terminal");
    await waitFor(() => expect(host.calls("draft").length).toBeGreaterThan(reads));
    expect(await draftCard("retry.rs:7")).toBe(card);
    expect(within(card).getByRole("textbox", { name: "Comment" })).toHaveValue(suggestion);
    fireEvent.keyDown(within(card).getByRole("textbox", { name: "Comment" }), { key: "Enter", metaKey: true });
    expect(await within(card).findByText("Saved.")).toBeInTheDocument();
    await waitFor(() => expect(within(card).queryByRole("textbox", { name: "Comment" })).not.toBeInTheDocument());
    expect(card).toHaveTextContent("Cap the delay.");
    expect(host.calls("draft").filter((args) => args.length > 1)).toEqual([[RUN, "text", "1", suggestion]]);

    fireEvent.click(screen.getByRole("button", { name: "Diff" }));
    expect(await draftCard("retry.rs:7")).toHaveTextContent("2u64.saturating_pow(n)");
  }, 30_000);

  it("says Failed: in red on the card and keeps the editor open when wooper-draft refuses an edit", async () => {
    renderReview({}, { refuse: (action, args) => (action === "draft" && args[1] === "text" ? "wooper-draft: the drafts are busy" : null) });
    await walkthrough();
    const card = await draftCard("retry.rs:7");
    fireEvent.click(within(card).getByRole("button", { name: "Edit" }));
    fireEvent.input(within(card).getByRole("textbox", { name: "Comment" }), { target: { value: "**nit:** cap it" } });
    fireEvent.click(within(card).getByRole("button", { name: "Save" }));
    expect(await within(card).findByRole("alert")).toHaveTextContent("Failed: wooper-draft: the drafts are busy");
    expect(within(card).getByRole("textbox", { name: "Comment" })).toHaveValue("**nit:** cap it");
  }, 30_000);

  it("discards your own draft comment from its card, which goes from the walkthrough, the decision bar's count, and the Diff", async () => {
    const host = renderReview();
    await walkthrough();
    await draftCard("retry.rs:7");
    host.changeFromElsewhere(RUN, "add", "src/retry.rs", "RIGHT", "3", "Why three attempts?");
    const mine = await draftCard("retry.rs:3");
    expect(mine).toHaveTextContent("You · draft comment · retry.rs:3 · included");
    // In the header, in keyboard order: Leave out, Edit, Discard.
    expect(headButtons(mine)).toEqual(["Leave out", "Edit", "Discard"]);
    expect(within(mine).getAllByRole("button").map((button) => button.textContent)).toEqual(["Leave out", "Edit", "Discard"]);
    fireEvent.click(within(mine).getByRole("button", { name: "Discard" }));
    expect(getStatus(mine)).toHaveTextContent("Discarding…");
    // The card is gone, so the corner by Decide says what happened.
    expect(await screen.findByText("Discarded. Your draft comment on retry.rs:3 is out of the review.")).toHaveAttribute("role", "status");
    expect(screen.queryByRole("region", { name: "Draft comment on retry.rs:3" })).not.toBeInTheDocument();
    expect(host.calls("draft").filter((args) => args.length > 1).at(-1)).toEqual([RUN, "remove", "you-1"]);
    fireEvent.click(screen.getByRole("button", { name: /^Decide / }));
    await waitFor(() => expect(screen.getByRole("group", { name: "Your decision" })).toHaveTextContent("1 draft comment: 1 included · 0 left out"));

    fireEvent.click(screen.getByRole("button", { name: "Diff" }));
    await draftCard("retry.rs:7");
    expect(screen.queryByRole("region", { name: "Draft comment on retry.rs:3" })).not.toBeInTheDocument();
  }, 30_000);

  it("calls a comment saved before comments had an origin yours, and one from an answer From Ask", async () => {
    renderReview({
      drafts: {
        event: "COMMENT",
        message: "",
        findings: { "1": { included: true }, "you-1": { included: true }, "you-2": { included: true } },
        comments: [
          { id: "you-1", path: "src/retry.rs", line: 3, side: "RIGHT", text: "Why three attempts?" },
          { id: "you-2", path: "src/retry.rs", line: 5, side: "RIGHT", text: "It backs off.", origin: "ask", chat: "0a".repeat(16) },
        ],
      },
    });
    await walkthrough();
    expect(await draftCard("retry.rs:3")).toHaveTextContent("You · draft comment · retry.rs:3 · included");
    expect(await draftCard("retry.rs:5")).toHaveTextContent("From Ask · draft comment · retry.rs:5 · included");
  }, 30_000);

  it("turns a view off for every review from the Views menu, and shows no summary for a view without data", async () => {
    const host = renderReview({ co_change: [] });
    await walkthrough();
    expect(screen.queryByLabelText("Files that usually change with these")).not.toBeInTheDocument();
    fireEvent.click(await viewsButton());
    const calls = await screen.findByRole("menuitemcheckbox", { name: /^Calls before and after/ });
    expect(screen.getByRole("menuitemcheckbox", { name: /^Files that usually change with these/ })).toHaveTextContent("Nothing for this review.");
    expect(screen.queryByRole("menuitemcheckbox", { name: /How the changed code connects/ })).not.toBeInTheDocument();
    fireEvent.click(calls);
    await waitFor(() => expect(screen.queryByRole("group", { name: /calls before and after this change/ })).not.toBeInTheDocument());
    expect(screen.getByRole("button", { name: /^Views · 1 off/ })).toBeInTheDocument();

    // Off for every review the page opens next, too.
    fireEvent.click(screen.getByRole("button", { name: /^Views · 1 off/ }));
    host.open("/reviews/20310727T021000Z-133");
    await screen.findByRole("button", { name: "Open the map" }, SLOW);
    await waitFor(() => expect(screen.getByRole("button", { name: /^Views · 1 off/ })).toBeInTheDocument(), SLOW);
  }, 30_000);

  it("waits as Decide until clicked, then submits through the host, which confirms first", async () => {
    const confirmSubmit = vi.fn().mockResolvedValue(true);
    const host = renderReview({}, { confirmSubmit });
    await walkthrough();
    expect(screen.queryByRole("group", { name: "Your decision" })).not.toBeInTheDocument();
    // The folded decision says Decide with the drafts' counts, and no "…".
    fireEvent.click(screen.getByRole("button", { name: "Decide 1 included · 0 left out" }));
    const bar = screen.getByRole("group", { name: "Your decision" });
    expect(bar).toHaveTextContent("1 draft comment: 1 included · 0 left out");
    expect(within(bar).getByRole("radio", { name: "Approve" })).toBeChecked();
    fireEvent.click(await enabled(() => within(bar).getByRole("button", { name: "Submit review" })));
    // An approval goes back to the list, which says what it did.
    expect(await screen.findByText(APPROVED)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Back to the list" })).not.toBeInTheDocument();
    expect(confirmSubmit).toHaveBeenCalledOnce();
    expect(host.calls("submit")).toEqual([[RUN]]);
    // Opened again, it offers no decision, and the card's changes are disabled, and it says why.
    host.open(`/reviews/${RUN}`);
    await walkthrough();
    await waitFor(() => expect(screen.queryByRole("button", { name: /^Decide / })).not.toBeInTheDocument());
    await waitFor(async () => expect(within(await draftCard("retry.rs:7")).getByRole("button", { name: "Leave out" })).toBeDisabled());
    const card = await draftCard("retry.rs:7");
    expect(within(card).getByRole("button", { name: "Edit" })).toHaveAccessibleDescription("The review was submitted, so its drafts no longer change.");
  }, 30_000);

  it("saves Comment or Approve with wooper-draft, and asks before an approval of a run that is not safe to approve, which Approve anyway sends", async () => {
    const confirmSubmit = vi.fn().mockResolvedValue(true);
    const host = renderReview({ findings: findingsOf("question") }, { confirmSubmit });
    await walkthrough();
    fireEvent.click(screen.getByRole("button", { name: /^Decide / }));
    const bar = screen.getByRole("group", { name: "Your decision" });
    // A run not safe to approve starts as a comment with its comment included.
    expect(bar).toHaveTextContent("1 draft comment: 1 included · 0 left out");
    expect(within(bar).getByRole("radio", { name: "Comment" })).toBeChecked();
    expect(await draftCard("retry.rs:7")).toHaveTextContent("Wooper's draft comment · question · retry.rs:7 · included");
    fireEvent.click(within(bar).getByRole("radio", { name: "Approve" }));
    await waitFor(() => expect(host.calls("draft").filter((args) => args.length > 1)).toEqual([[RUN, "approve"]]));
    fireEvent.click(await enabled(() => within(bar).getByRole("button", { name: "Submit review" })));
    // The page asks itself, before Prompting Time's confirmation, which could only show the refusal.
    const anyway = await within(bar).findByRole("button", { name: "Approve anyway" });
    expect(within(bar).getByText(/^Wooper flagged a question on this PR: The delay overflows$/)).toBeInTheDocument();
    expect(within(bar).getByRole("button", { name: "Post as comment" })).toBeInTheDocument();
    // The refusal's buttons ask what to do, in place of Submit review.
    expect(within(bar).queryByRole("button", { name: "Submit review" })).not.toBeInTheDocument();
    expect(host.calls("submit")).toEqual([]);
    expect(confirmSubmit).not.toHaveBeenCalled();
    fireEvent.click(await enabled(() => anyway));
    expect(await screen.findByText(APPROVED)).toBeInTheDocument();
    expect(host.calls("submit")).toEqual([[RUN, "--approve-anyway"]]);
    expect(host.refusals).toEqual([]);
    expect(confirmed(confirmSubmit).event).toBe("APPROVE");
  }, 30_000);

  it("posts an approval of a run that is not safe to approve as a comment when the user picks Post as comment", async () => {
    const confirmSubmit = vi.fn().mockResolvedValue(true);
    const host = renderReview({ findings: findingsOf("caller_visible_bug") }, { confirmSubmit });
    await walkthrough();
    fireEvent.click(screen.getByRole("button", { name: /^Decide / }));
    const bar = screen.getByRole("group", { name: "Your decision" });
    fireEvent.click(within(bar).getByRole("radio", { name: "Approve" }));
    await waitFor(() => expect(host.calls("draft").filter((args) => args.length > 1)).toEqual([[RUN, "approve"]]));
    fireEvent.click(await enabled(() => within(bar).getByRole("button", { name: "Submit review" })));
    expect(await within(bar).findByText(/Wooper flagged a bug on this PR: The delay overflows/)).toBeInTheDocument();
    fireEvent.click(await enabled(() => within(bar).getByRole("button", { name: "Post as comment" })));
    // It goes back to the list, which says it posted.
    expect(await screen.findByText("Posted review for example-org/widgets#131.", {}, SLOW)).toBeInTheDocument();
    // Opened again, the decision bar's place shows the review as posted, with its message to edit.
    fireEvent.click(await screen.findByRole("button", { name: /^feat\(upload\): retry uploads with a policy/ }, SLOW));
    const posted = await screen.findByRole("region", { name: "Your review on GitHub" }, SLOW);
    expect(posted).toHaveTextContent("Your review on GitHub · Commented");
    expect(within(posted).getByRole("button", { name: "Add a comment" })).toBeInTheDocument();
    expect(host.calls("draft").filter((args) => args.length > 1)).toEqual([[RUN, "approve"], [RUN, "comment"]]);
    expect(host.calls("submit")).toEqual([[RUN]]);
    expect(confirmed(confirmSubmit).event).toBe("COMMENT");
    expect(screen.queryByRole("button", { name: "Approve anyway" })).not.toBeInTheDocument();
  }, 30_000);

  it("names each of several flagged findings, and offers no Post as comment while a comment would post nothing", async () => {
    const two = findingsOf("question");
    two.findings.push({ ...two.findings[0], id: "2", line: 9, title: "The jitter is unseeded", kind: "ci_failure" });
    const host = renderReview({ findings: two });
    await walkthrough();
    fireEvent.click(screen.getByRole("button", { name: /^Decide / }));
    const bar = screen.getByRole("group", { name: "Your decision" });
    host.changeFromElsewhere(RUN, "leave-out", "1");
    host.changeFromElsewhere(RUN, "leave-out", "2");
    fireEvent.click(within(bar).getByRole("radio", { name: "Approve" }));
    await waitFor(() => expect(within(bar).getByRole("radio", { name: "Approve" })).toBeChecked());
    await waitFor(() => expect(bar).toHaveTextContent("0 included · 2 left out"));
    fireEvent.click(await enabled(() => within(bar).getByRole("button", { name: "Submit review" })));
    expect(await within(bar).findByText(/Wooper flagged a CI failure and a question on this PR:/)).toBeInTheDocument();
    expect(within(bar).getAllByRole("listitem").map((item) => item.textContent)).toEqual(["The delay overflows", "The jitter is unseeded"]);
    expect(within(bar).getByRole("button", { name: "Post as comment" })).toBeDisabled();
  }, 30_000);

  it("asks the same when wooper-submit refuses an approval the page thought safe, as after the drafts changed elsewhere", async () => {
    const confirmSubmit = vi.fn().mockResolvedValue(true);
    // The page read the run as safe to approve; wooper-submit, which judges the findings, refuses it.
    const host = renderReview({ findings: findingsOf("question"), safe_to_approve: true }, { confirmSubmit });
    await walkthrough();
    fireEvent.click(screen.getByRole("button", { name: /^Decide / }));
    const bar = screen.getByRole("group", { name: "Your decision" });
    fireEvent.click(within(bar).getByRole("radio", { name: "Approve" }));
    await waitFor(() => expect(host.calls("draft").filter((args) => args.length > 1)).toEqual([[RUN, "approve"]]));
    fireEvent.click(await enabled(() => within(bar).getByRole("button", { name: "Submit review" })));
    expect(await within(bar).findByText(/Wooper flagged a question on this PR: The delay overflows/)).toBeInTheDocument();
    expect(host.refusals).toEqual([11]);
    expect(within(bar).queryByRole("alert")).not.toBeInTheDocument();
    fireEvent.click(await enabled(() => within(bar).getByRole("button", { name: "Approve anyway" })));
    expect(await screen.findByText(APPROVED)).toBeInTheDocument();
    expect(host.calls("submit")).toEqual([[RUN], [RUN, "--approve-anyway"]]);
  }, 30_000);

  it("saves the decision bar's message with wooper-draft and submits an approval with no comments that says lgtm", async () => {
    const confirmSubmit = vi.fn().mockResolvedValue(true);
    const host = renderReview({ findings: { ...findingsOf("nit"), findings: [] } }, { confirmSubmit });
    await walkthrough();
    fireEvent.click(screen.getByRole("button", { name: /^Decide / }));
    const bar = screen.getByRole("group", { name: "Your decision" });
    // A safe run without findings starts as an approval with no comments, and the message box empty.
    expect(bar).toHaveTextContent("0 draft comments: 0 included · 0 left out");
    expect(within(bar).getByRole("radio", { name: "Approve" })).toBeChecked();
    const message = within(bar).getByRole("textbox", { name: "Review message" });
    expect(message).toHaveValue("");
    // Submit review saves what the box holds first, even when its blur did not.
    fireEvent.input(message, { target: { value: "lgtm" } });
    fireEvent.click(await enabled(() => within(bar).getByRole("button", { name: "Submit review" })));
    expect(await screen.findByText(APPROVED)).toBeInTheDocument();
    expect(host.calls("draft").filter((args) => args.length > 1)).toEqual([[RUN, "message", "lgtm"]]);
    // The confirmation showed the message.
    const request = confirmed(confirmSubmit);
    expect([request.event, request.body, request.comments]).toEqual(["APPROVE", "lgtm", []]);
  }, 30_000);

  it("says why a comment review with no comments and no message can't be submitted, and submits one with a message", async () => {
    const confirmSubmit = vi.fn().mockResolvedValue(true);
    const host = renderReview({ findings: findingsOf("question") }, { confirmSubmit });
    await walkthrough();
    fireEvent.click(screen.getByRole("button", { name: /^Decide / }));
    const bar = screen.getByRole("group", { name: "Your decision" });
    // A run not safe to approve starts as a comment with its comment included; left out, there is
    // nothing to submit.
    expect(bar).toHaveTextContent("1 draft comment: 1 included · 0 left out");
    fireEvent.click(within(await draftCard("retry.rs:7")).getByRole("button", { name: "Leave out" }));
    await waitFor(() => expect(bar).toHaveTextContent("1 draft comment: 0 included · 1 left out"));
    const submit = within(bar).getByRole("button", { name: "Submit review" });
    expect(submit).toBeDisabled();
    expect(within(bar).getByText(NOTHING_TO_SUBMIT)).toBeVisible();
    expect(submit).toHaveAccessibleDescription(NOTHING_TO_SUBMIT);
    const message = within(bar).getByRole("textbox", { name: "Review message" });
    expect(message).toHaveAttribute("placeholder", "Message (optional)");
    // Blanks are no message.
    typeAndLeave(message, "  ");
    await waitFor(() => expect(host.calls("draft").filter((args) => args.length > 1)).toEqual([[RUN, "leave-out", "1"], [RUN, "message", "  "]]));
    expect(submit).toBeDisabled();
    expect(within(bar).getByText(NOTHING_TO_SUBMIT)).toBeVisible();

    typeAndLeave(message, "Thanks, nothing from me.");
    expect(within(bar).queryByText(NOTHING_TO_SUBMIT)).not.toBeInTheDocument();
    fireEvent.click(await enabled(() => submit));
    expect(await screen.findByText("Posted review for example-org/widgets#131.", {}, SLOW)).toBeInTheDocument();
    const request = confirmed(confirmSubmit);
    expect([request.event, request.body, request.comments]).toEqual(["COMMENT", "Thanks, nothing from me.", []]);
  }, 30_000);

  it("names the included comments outside the PR's change when wooper-submit refuses them, with no button to send them anyway", async () => {
    const confirmSubmit = vi.fn().mockResolvedValue(true);
    // A nit on a line of src/client.rs the PR leaves alone, which the review run marked outside the diff.
    const host = renderReview({ findings: findingsOf("nit", "approve_once_ci_passes", { path: "src/client.rs", line: 9, in_diff: false }) }, { confirmSubmit });
    await walkthrough();
    fireEvent.click(screen.getByRole("button", { name: /^Decide / }));
    const bar = screen.getByRole("group", { name: "Your decision" });
    // The approval the safe run starts as leaves it out, since GitHub would refuse it; a terminal includes it.
    expect(bar).toHaveTextContent("1 draft comment: 0 included · 1 left out");
    host.changeFromElsewhere(RUN, "include", "1");
    await waitFor(() => expect(bar).toHaveTextContent("1 draft comment: 1 included · 0 left out"));
    fireEvent.click(await enabled(() => within(bar).getByRole("button", { name: "Submit review" })));
    expect(await within(bar).findByText(OUTSIDE_THE_CHANGE)).toBeInTheDocument();
    expect(within(bar).getByText("finding 1: The delay overflows (src/client.rs:9)")).toBeInTheDocument();
    // It is not repeated as an error, and no flag lets it through.
    expect(within(bar).queryByRole("alert")).not.toBeInTheDocument();
    await enabled(() => within(bar).getByRole("button", { name: "Submit review" }));
    // Its text is a question, which takes no fix, so there is no Generate fixes either.
    expect(within(bar).getAllByRole("button").map((button) => button.textContent)).toEqual(["Edit drafts in Diff", "Submit review", "Hide D"]);
    expect(host.refusals).toEqual([14]);
    expect(confirmSubmit).not.toHaveBeenCalled();
  }, 30_000);

  it("starts a run not safe to approve as a comment that leaves out only the comments outside the PR's diff, and says why", async () => {
    // A question, which makes the run not safe to approve, on a line of src/client.rs the PR leaves alone.
    renderReview({ findings: findingsOf("question", "approve_once_ci_passes", { path: "src/client.rs", line: 9, in_diff: false }) });
    await walkthrough();
    fireEvent.click(screen.getByRole("button", { name: /^Decide / }));
    const bar = screen.getByRole("group", { name: "Your decision" });
    expect(bar).toHaveTextContent("1 draft comment: 0 included · 1 left out");
    expect(within(bar).getByRole("radio", { name: "Comment" })).toBeChecked();
    fireEvent.click(within(bar).getByRole("button", { name: "Edit drafts in Diff" }));
    expect(await draftCard("client.rs:9")).toHaveTextContent("Wooper's draft comment · question · client.rs:9 · left out: line isn't in the PR's diff");
  }, 30_000);

  it("opens the decision bar once you scroll to the end", async () => {
    renderReview();
    await walkthrough();
    const scroller = document.querySelector<HTMLElement>(".walk-scroll")!;
    Object.defineProperties(scroller, { scrollHeight: { value: 2000 }, clientHeight: { value: 800 }, scrollTop: { value: 1200, writable: true } });
    fireEvent.scroll(scroller);
    expect(screen.getByRole("group", { name: "Your decision" })).toBeInTheDocument();
  }, 30_000);

  it("folds the decision bar to Decide with Hide or d, keeping the typed message, and opens it again with the button or d", async () => {
    const host = renderReview();
    await walkthrough();
    fireEvent.click(screen.getByRole("button", { name: /^Decide / }));
    const message = () => within(screen.getByRole("group", { name: "Your decision" })).getByRole("textbox", { name: "Review message" });
    // Typed, not yet saved: the box hasn't lost focus.
    fireEvent.input(message(), { target: { value: "Thanks, one question." } });
    fireEvent.click(screen.getByRole("button", { name: "Hide" }));
    expect(screen.queryByRole("group", { name: "Your decision" })).not.toBeInTheDocument();
    const decide = screen.getByRole("button", { name: "Decide 1 included · 0 left out" });
    expect(decide).toHaveAttribute("aria-keyshortcuts", "d");
    await waitFor(() => expect(decide).toHaveFocus());
    // d on the Decide button opens the bar with the message as typed, and the focus on the choice.
    fireEvent.keyDown(decide, { key: "d" });
    expect(message()).toHaveValue("Thanks, one question.");
    const approve = within(screen.getByRole("group", { name: "Your decision" })).getByRole("radio", { name: "Approve" });
    await waitFor(() => expect(approve).toHaveFocus());
    // d typed in the message is a letter.
    fireEvent.keyDown(message(), { key: "d" });
    expect(screen.getByRole("group", { name: "Your decision" })).toBeInTheDocument();
    // d on the choice folds the bar, and the focus goes to Decide.
    fireEvent.keyDown(approve, { key: "d" });
    expect(screen.queryByRole("group", { name: "Your decision" })).not.toBeInTheDocument();
    await waitFor(() => expect(screen.getByRole("button", { name: /^Decide / })).toHaveFocus());
    // d from the page opens it without taking the focus from where you read; nothing was saved.
    document.body.focus();
    press("d");
    expect(message()).toHaveValue("Thanks, one question.");
    expect(document.body).toHaveFocus();
    expect(host.calls("draft").filter((args) => args.length > 1)).toEqual([]);
  }, 30_000);

  it("keeps the decision bar hidden in every review until you open it, even at a walkthrough's end", async () => {
    const host = renderReview();
    await walkthrough();
    fireEvent.click(screen.getByRole("button", { name: /^Decide / }));
    fireEvent.click(screen.getByRole("button", { name: "Hide" }));
    host.open(`/reviews/${NAME_RUN}`);
    await waitFor(() => expect(screen.getByRole("region", { name: "Verdict" })).not.toHaveTextContent("Review 1 · 2252c0f"), SLOW);
    const scroller = document.querySelector<HTMLElement>(".walk-scroll")!;
    Object.defineProperties(scroller, { scrollHeight: { value: 2000 }, clientHeight: { value: 800 }, scrollTop: { value: 1200, writable: true } });
    fireEvent.scroll(scroller);
    expect(screen.queryByRole("group", { name: "Your decision" })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: /^Decide / }));
    expect(screen.getByRole("group", { name: "Your decision" })).toBeInTheDocument();
    // Opened again, it shows in the first review, which opened it before.
    host.open(`/reviews/${RUN}`);
    await waitFor(() => expect(screen.getByRole("region", { name: "Verdict" })).toHaveTextContent("Review 1 · 2252c0f"), SLOW);
    expect(screen.getByRole("group", { name: "Your decision" })).toBeInTheDocument();
  }, 30_000);

  it("opens a hidden decision bar when wooper-submit refuses the submit, for @-mentions or an approval not safe to approve", async () => {
    const confirmSubmit = vi.fn().mockResolvedValue(true);
    renderReview({ findings: { ...findingsOf("nit"), findings: [] } }, { confirmSubmit });
    await walkthrough();
    fireEvent.click(screen.getByRole("button", { name: /^Decide / }));
    fireEvent.input(within(screen.getByRole("group", { name: "Your decision" })).getByRole("textbox", { name: "Review message" }), { target: { value: "cc @sam" } });
    fireEvent.click(await enabled(() => screen.getByRole("button", { name: "Submit review" })));
    // Hidden while wooper-submit checks the review.
    fireEvent.click(screen.getByRole("button", { name: "Hide" }));
    expect(screen.queryByRole("group", { name: "Your decision" })).not.toBeInTheDocument();
    const bar = await screen.findByRole("group", { name: "Your decision" });
    expect(bar).toHaveTextContent("Posting would notify these people or teams on GitHub:");
    expect(within(bar).getByRole("button", { name: "Post anyway" })).toBeInTheDocument();
    expect(confirmSubmit).not.toHaveBeenCalled();
  }, 30_000);

  it("opens a hidden decision bar when wooper-submit refuses an approval the page thought safe", async () => {
    const host = renderReview({ findings: findingsOf("question"), safe_to_approve: true });
    await walkthrough();
    fireEvent.click(screen.getByRole("button", { name: /^Decide / }));
    fireEvent.click(within(screen.getByRole("group", { name: "Your decision" })).getByRole("radio", { name: "Approve" }));
    await waitFor(() => expect(host.calls("draft").filter((args) => args.length > 1)).toEqual([[RUN, "approve"]]));
    fireEvent.click(await enabled(() => screen.getByRole("button", { name: "Submit review" })));
    fireEvent.click(screen.getByRole("button", { name: "Hide" }));
    const bar = await screen.findByRole("group", { name: "Your decision" });
    expect(await within(bar).findByRole("button", { name: "Approve anyway" })).toBeInTheDocument();
    expect(host.refusals).toEqual([11]);
  }, 30_000);

  it("shows the diff as before when the review wrote no overview", async () => {
    renderReview({ overview: null });
    expect(await screen.findByRole("region", { name: "Submit review" }, SLOW)).toBeInTheDocument();
    await screen.findByRole("button", { name: "Rerun review" }, SLOW);
    expect(screen.queryByRole("navigation", { name: "Walkthrough" })).not.toBeInTheDocument();
    expect(screen.queryByRole("group", { name: "Show the review as" })).not.toBeInTheDocument();
    expect(screen.queryByRole("region", { name: "Verdict" })).not.toBeInTheDocument();
    expect(screen.getByRole("note")).toHaveTextContent("New commits since this review");
  }, 30_000);

  it("says why on the diff when Wooper dropped the whole overview", async () => {
    renderReview({ overview: null, overview_dropped: "overview lacks layers" });
    expect(await screen.findByRole("region", { name: "Submit review" }, SLOW)).toBeInTheDocument();
    expect(screen.queryByRole("navigation", { name: "Walkthrough" })).not.toBeInTheDocument();
    expect(screen.getByText("Wooper dropped this review's overview, so it has no walkthrough: overview lacks layers.")).toBeInTheDocument();
  }, 30_000);

  it("says in one quiet line under the verdict what Wooper left out or trimmed of the overview, and a click lists each part with why", async () => {
    renderReview({ overview_problems: [TRIMMED] });
    await walkthrough();
    const verdict = document.querySelector<HTMLElement>('[data-part="verdict"]')!;
    const line = within(verdict).getByText("Wooper trimmed 1 place: its lines 82–98 span 2 changes in the diff (60–88 and 92–98), so the walkthrough shows 82–88.");
    const detail = within(verdict).getByText("Place “Existing callers”: its lines 82–98 span 2 changes in the diff (60–88 and 92–98), so the walkthrough shows 82–88. Wooper trimmed it.");
    expect(detail).not.toBeVisible();
    fireEvent.click(line);
    expect(detail).toBeVisible();
  }, 30_000);

  it("counts each kind of part Wooper left out or trimmed when there is more than one", async () => {
    const range = (at: string) => ({ action: "left out", item: "layer range", at, title: "Client", reason: "it names src/other.rs, which the diff does not change" });
    renderReview({ overview_problems: [range("layers[1].ranges[0]"), TRIMMED, range("layers[1].ranges[1]")] });
    await walkthrough();
    expect(document.querySelector(".walk-problems summary")).toHaveTextContent("Wooper left out 2 layer ranges and trimmed 1 place.");
    expect(document.querySelectorAll(".walk-problems li")).toHaveLength(3);
    expect(document.querySelector(".walk-problems li")).toHaveTextContent(
      "Layer range “Client”: it names src/other.rs, which the diff does not change. Wooper left it out.",
    );
  }, 30_000);

  it("says nothing of problems when Wooper kept every part of the overview", async () => {
    renderReview();
    await walkthrough();
    expect(document.querySelector(".walk-problems")).toBeNull();
  }, 30_000);

  it("tints a failed review's first section red, as the verdict banner would be", async () => {
    openReview("20310727T005510Z-109");
    const heading = await screen.findByRole("heading", { name: "Review failed" }, SLOW);
    expect(heading.closest("section")).toHaveAttribute("data-tone", "error");
    expect(heading.closest("section")).toHaveClass("verdict-banner");
  }, 30_000);
});

describe("Places to look", () => {
  /** Place `number`'s entry in the list of places. */
  const tab = (number: number) => screen.getByRole("tab", { name: new RegExp(`^${number}`) });
  /** The selected place. */
  const panel = () => screen.getByRole("tabpanel");
  /** The lines the selected place's code draws, as "<number> <type>". */
  const codeLines = async () => {
    let lines: string[] = [];
    await waitFor(() => {
      const root = panel().querySelector(".place-code diffs-container")?.shadowRoot;
      lines = [...(root?.querySelectorAll("[data-line][data-line-type]") ?? [])].map((row) => `${row.getAttribute("data-line")} ${row.getAttribute("data-line-type")}`);
      expect(lines.length).toBeGreaterThan(0);
    }, SLOW);
    return lines;
  };

  it("lists each place with its lines and draft comments, and shows the first beside the list with its reason, evidence, and code from places.patch", async () => {
    openReview(NAME_RUN);
    await walkthrough();
    const list = screen.getByRole("tablist", { name: "Places to look" });
    expect(list).toHaveAttribute("aria-orientation", "vertical");
    expect(within(list).getAllByRole("tab").map((item) => item.textContent)).toEqual([
      "1Names with spaces now failcreate.go:11–13",
      "2Two dashes passname.go:6 · 1 draft comment",
    ]);
    expect(tab(1)).toHaveAttribute("aria-selected", "true");
    expect(tab(2)).toHaveAttribute("aria-selected", "false");
    expect(tab(1)).toHaveAttribute("aria-controls", panel().id);
    expect(panel()).toHaveAttribute("aria-labelledby", tab(1).id);
    expect(panel()).toHaveTextContent("Place 1 of 2 · create.go:11–13");
    expect(within(panel()).getByText("Names with spaces now fail")).toHaveClass("place-title");
    expect(panel().querySelector(".place-reason")).toHaveTextContent("slugify used to fix them.");
    expect(panel().querySelector(".place-evidence")).toHaveTextContent("Read, not run · read Create");
    // The code is always open: no Show code.
    expect(screen.queryByRole("button", { name: "Show code" })).not.toBeInTheDocument();
    const code = panel().querySelector(".place-code")!;
    expect(code).toHaveTextContent("internal/projects/create.go:11–13");
    expect(within(code as HTMLElement).getByRole("button", { name: "Open in Diff" })).toBeInTheDocument();
    // Lines 8 and 9, the comment above Create, are in places.patch but not in diff.patch's hunk.
    expect(await codeLines()).toEqual([
      "8 context", "9 context", "10 context",
      "11 change-deletion", "12 change-deletion",
      "11 change-addition", "12 change-addition", "13 change-addition", "14 change-addition",
      "15 context",
      "14 change-deletion", "15 change-deletion", "16 change-deletion", "17 change-deletion",
    ]);
    expect(within(panel()).getByRole("button", { name: "Next: 2 · Two dashes pass j" })).toBeInTheDocument();
  }, 30_000);

  it("moves the selection with j and k, a click, and Next, staying in Places to look, and the focus on the list follows it", async () => {
    openReview(NAME_RUN);
    const nav = await walkthrough();
    press("j");
    expect(tab(2)).toHaveAttribute("aria-selected", "true");
    expect(tab(1)).toHaveAttribute("aria-selected", "false");
    expect(panel()).toHaveAttribute("aria-labelledby", tab(2).id);
    expect(panel()).toHaveTextContent("Place 2 of 2 · name.go:6");
    expect(panel().querySelector(".place-code")).toHaveTextContent("internal/projects/name.go:6");
    expect(within(nav).getByRole("button", { name: /^2Two dashes pass/ })).toHaveAttribute("aria-current", "true");
    // j stays in the section: no place opens in the code below, and nothing dims.
    expect(placeCard()).toBeNull();
    expect(document.querySelector(".walkthrough")).not.toHaveAttribute("data-dim");
    // It wraps at the ends.
    press("j");
    expect(tab(1)).toHaveAttribute("aria-selected", "true");
    press("k");
    expect(tab(2)).toHaveAttribute("aria-selected", "true");

    fireEvent.click(tab(1));
    expect(tab(1)).toHaveAttribute("aria-selected", "true");
    tab(1).focus();
    fireEvent.keyDown(tab(1), { key: "j" });
    expect(tab(2)).toHaveAttribute("aria-selected", "true");
    expect(tab(2)).toHaveFocus();

    // Next keeps the focus, naming the place after the new one.
    const next = within(panel()).getByRole("button", { name: /^Next: / });
    expect(next).toHaveTextContent("Next: 1 · Names with spaces now fail");
    next.focus();
    fireEvent.click(next);
    expect(tab(1)).toHaveAttribute("aria-selected", "true");
    expect(next).toHaveFocus();
    expect(next).toHaveTextContent("Next: 2 · Two dashes pass");
  }, 30_000);

  it("shows the whole reason, and a line on what the code does when the overview has one", async () => {
    const { nameOverview } = await import("../fixtures");
    const overview = nameOverview();
    overview.places[0].reason = "Create returns 400 for an empty name. The store also refuses it, so the check is only a clearer error.";
    overview.places[0].context = "`Create` makes the project and the bucket it stores files in.";
    openReview(NAME_RUN, { overview });
    await walkthrough();
    expect(panel().querySelector(".place-context")).toHaveTextContent("Create makes the project and the bucket it stores files in.");
    expect(panel().querySelector(".place-context code")).toHaveTextContent("Create");
    expect(follows(panel().querySelector(".place-title")!, panel().querySelector(".place-context")!)).toBe(true);
    expect(follows(panel().querySelector(".place-context")!, panel().querySelector(".place-reason")!)).toBe(true);
    expect(panel().querySelector(".place-reason")).toHaveTextContent(/^Create returns 400 for an empty name\. The store also refuses it, so the check is only a clearer error\.$/);
    // A place without one shows nothing in its place.
    press("j");
    expect(panel().querySelector(".place-context")).toBeNull();
  }, 30_000);

  it("shows the selected place as a paragraph: what this part is and what the PR changes, then what could go wrong and what to check under light labels", async () => {
    const { nameOverview } = await import("../fixtures");
    const overview = nameOverview();
    const { reason: _, ...first } = overview.places[0];
    overview.places[0] = {
      ...first,
      context: "`Create` makes a project and names its storage bucket after it.",
      does: "Before this PR, `my app` became the bucket `my-app`. Now Create refuses a name with spaces.",
      risk: "`my app` now gets 400, where it became `my-app`.",
      check: "Does the API doc still promise slugs?",
    };
    const { reason: __, ...second } = overview.places[1];
    overview.places[1] = { ...second, does: "Lets a--b through.", risk: "A bucket named a--b.", check: "Is a--b a valid bucket name?" };
    openReview(NAME_RUN, { overview });
    await walkthrough();
    const lines = () => [...panel().querySelectorAll(".place-title, .place-context, .place-what, .place-risk, .place-check, .place-reason")].map((line) => line.textContent);
    expect(lines()).toEqual([
      "Names with spaces now fail",
      "Create makes a project and names its storage bucket after it. Before this PR, my app became the bucket my-app. Now Create refuses a name with spaces.",
      "What could go wrong: my app now gets 400, where it became my-app.",
      "What to check: Does the API doc still promise slugs?",
    ]);
    // One block of prose, its three parts in order, each label a quiet span before its words.
    const text = panel().querySelector(".place-text")!;
    expect([...text.children].map((p) => p.className)).toEqual(["place-what", "place-risk", "place-check"]);
    expect([...text.querySelectorAll(".place-part")].map((label) => label.textContent)).toEqual(["What could go wrong:", "What to check:"]);
    expect(panel().querySelector(".place-what code")).toHaveTextContent("Create");
    expect(panel().querySelector(".place-risk code")).toHaveTextContent("my app");
    expect(follows(panel().querySelector(".place-check")!, panel().querySelector(".place-evidence")!)).toBe(true);
    // A place without context starts with what the PR changes.
    press("j");
    expect(lines()).toEqual(["Two dashes pass", "Lets a--b through.", "What could go wrong: A bucket named a--b.", "What to check: Is a--b a valid bucket name?"]);
  }, 30_000);

  it("Open in Diff shows the Diff at the place's file with its lines scrolled into view", async () => {
    const scrolled = vi.fn();
    Element.prototype.scrollIntoView = function (this: Element) {
      scrolled(this.getAttribute("data-column-number"));
    };
    try {
      openReview(NAME_RUN);
      await walkthrough();
      fireEvent.click(within(panel()).getByRole("button", { name: "Open in Diff" }));
      expect(screen.getByRole("button", { name: "Diff" })).toHaveAttribute("aria-pressed", "true");
      expect(screen.getByRole("button", { name: /create\.go/ })).toHaveAttribute("aria-current", "true");
      await waitFor(() => expect(scrolled).toHaveBeenCalledWith("11"), SLOW);
      // Back to the walkthrough and to the Diff from the header, the Diff opens on its first file with a comment.
      fireEvent.click(screen.getByRole("button", { name: "Walkthrough" }));
      await walkthrough();
      fireEvent.click(screen.getByRole("button", { name: "Diff" }));
      expect(screen.getByRole("button", { name: /name\.go/ })).toHaveAttribute("aria-current", "true");
    } finally {
      // @ts-expect-error jsdom has no scrollIntoView; the test put one in for itself.
      delete Element.prototype.scrollIntoView;
    }
  }, 30_000);

  it("shows a review's place from diff.patch when the review saved no places.patch, as one from before Wooper saved it", async () => {
    openReview(NAME_RUN, { places_patch: null });
    await walkthrough();
    expect((await codeLines())[0]).toBe("10 context");
  }, 30_000);

  it("says so when the place's file is in neither patch", async () => {
    const { nameOverview } = await import("../fixtures");
    const overview = nameOverview();
    overview.places[1].path = "internal/projects/gone.go";
    openReview(NAME_RUN, { overview });
    await walkthrough();
    fireEvent.click(tab(2));
    expect(panel().querySelector(".place-code")).toHaveTextContent("internal/projects/gone.go isn't in the review's diff.");
  }, 30_000);
});

describe("draft comments in Places to look", () => {
  const tab = (number: number) => screen.getByRole("tab", { name: new RegExp(`^${number}`) });
  const panel = () => screen.getByRole("tabpanel");
  /** A draft comment's card at the selected place. */
  const placeDraft = (place: string) => within(panel()).findByRole("region", { name: `Draft comment on src/${place} in Places to look` }, SLOW);

  it("shows the selected place's draft comments with their actions, which change the draft everywhere", async () => {
    const host = renderReview();
    await walkthrough();
    const card = await placeDraft("retry.rs:7");
    expect(card).toHaveTextContent("Wooper's draft comment · nit · retry.rs:7 · included");
    expect(headButtons(card)).toEqual(["Leave out", "Edit"]);
    // The same comment shows under its line in its layer too, whose label names its file alone, so
    // the two copies' labels differ.
    const inLayer = await draftCard("retry.rs:7");
    expect(inLayer).not.toBe(card);
    expect(inLayer.closest('[data-part="places"]')).toBeNull();
    expect(screen.getAllByRole("region", { name: /^Draft comment on (src\/)?retry\.rs:7\b/ }).map((found) => found.getAttribute("aria-label"))).toEqual(
      expect.arrayContaining(["Draft comment on retry.rs:7", "Draft comment on src/retry.rs:7 in Places to look"]),
    );
    expect(within(panel()).queryByRole("button", { name: "Comment here" })).not.toBeInTheDocument();
    fireEvent.click(within(card).getByRole("button", { name: "Leave out" }));
    expect(await within(card).findByText("Left out.")).toBeInTheDocument();
    await waitFor(async () => expect(await draftCard("retry.rs:7")).toHaveTextContent("· left out"), SLOW);
    expect(host.calls("draft").filter((args) => args.length > 1)).toEqual([[RUN, "leave-out", "1"]]);

    // The user's own comment inside the place's lines shows there too, with Discard.
    host.changeFromElsewhere(RUN, "add", "src/retry.rs", "RIGHT", "6", "Why not cap it?");
    const mine = await placeDraft("retry.rs:6");
    expect(mine).toHaveTextContent("You · draft comment · retry.rs:6 · included");
    expect(headButtons(mine)).toEqual(["Leave out", "Edit", "Discard"]);
    expect(tab(1)).toHaveTextContent("retry.rs:6–8 · 2 draft comments");
    // A comment on a removed line whose old number is inside a place's lines isn't at the place.
    host.changeFromElsewhere(RUN, "add", "src/client.rs", "LEFT", "2", "Was three enough before?");
    expect(await screen.findByRole("region", { name: /^Other draft comments/ }, SLOW)).toHaveTextContent("Was three enough before?");
    expect(tab(2).textContent).toBe("2Five attempts, not threeclient.rs:2–3");
  }, 30_000);

  it("adds a draft comment with Comment here at a place with none, where Esc cancels and ⌘↵ saves", async () => {
    const host = renderReview();
    await walkthrough();
    press("j");
    expect(panel()).toHaveTextContent("No draft comment here.");
    fireEvent.click(within(panel()).getByRole("button", { name: "Comment here" }));
    const editor = within(screen.getByRole("group", { name: "Draft comment on client.rs:3" })).getByRole("textbox", { name: "Comment" });
    fireEvent.input(editor, { target: { value: "not this" } });
    fireEvent.keyDown(editor, { key: "Escape" });
    expect(within(panel()).queryByRole("textbox", { name: "Comment" })).not.toBeInTheDocument();
    // Esc closed the editor alone: the place stays selected.
    expect(tab(2)).toHaveAttribute("aria-selected", "true");

    fireEvent.click(within(panel()).getByRole("button", { name: "Comment here" }));
    const box = within(panel()).getByRole("textbox", { name: "Comment" });
    expect(box).toHaveValue("");
    fireEvent.input(box, { target: { value: "Why five?" } });
    // j and k typed in the box are words, not steps.
    fireEvent.keyDown(box, { key: "j" });
    expect(tab(2)).toHaveAttribute("aria-selected", "true");
    fireEvent.keyDown(box, { key: "Enter", metaKey: true });
    const card = await placeDraft("client.rs:3");
    expect(card).toHaveTextContent("You · draft comment · client.rs:3 · included");
    expect(card).toHaveTextContent("Why five?");
    expect(host.calls("draft").filter((args) => args.length > 1)).toEqual([[RUN, "add", "src/client.rs", "RIGHT", "3", "Why five?"]]);
    await waitFor(() => expect(within(panel()).queryByRole("textbox", { name: "Comment" })).not.toBeInTheDocument());
    expect(within(panel()).queryByRole("button", { name: "Comment here" })).not.toBeInTheDocument();
    expect(tab(2)).toHaveTextContent("client.rs:2–3 · 1 draft comment");
  }, 30_000);

  it("says Failed: and keeps what was typed when wooper-draft refuses the comment", async () => {
    renderReview({}, { refuse: (action, args) => (action === "draft" && args[1] === "add" ? "wooper-draft: the drafts are busy" : null) });
    await walkthrough();
    press("j");
    fireEvent.click(within(panel()).getByRole("button", { name: "Comment here" }));
    fireEvent.input(within(panel()).getByRole("textbox", { name: "Comment" }), { target: { value: "Why five?" } });
    fireEvent.click(within(panel()).getByRole("button", { name: /^Save draft/ }));
    expect(await within(panel()).findByRole("alert")).toHaveTextContent("Failed: wooper-draft: the drafts are busy");
    expect(within(panel()).getByRole("textbox", { name: "Comment" })).toHaveValue("Why five?");
  }, 30_000);

  it("lists the draft comments at no place after Places to look, with their actions", async () => {
    const host = renderReview();
    await walkthrough();
    await placeDraft("retry.rs:7");
    expect(screen.queryByRole("region", { name: /^Other draft comments/ })).not.toBeInTheDocument();
    host.changeFromElsewhere(RUN, "add", "src/retry.rs", "RIGHT", "3", "Why three attempts?");
    const others = await screen.findByRole("region", { name: /^Other draft comments/ }, SLOW);
    expect(screen.getByRole("heading", { name: /^Other draft comments/ })).toHaveTextContent("Other draft comments 1 · at no place to look");
    expect(follows(document.querySelector('[data-part="places"]')!, others)).toBe(true);
    const card = within(others).getByRole("region", { name: "Draft comment on retry.rs:3" });
    expect(headButtons(card)).toEqual(["Leave out", "Edit", "Discard"]);
    expect(within(panel()).queryByRole("region", { name: "Draft comment on src/retry.rs:3 in Places to look" })).not.toBeInTheDocument();
    fireEvent.click(within(card).getByRole("button", { name: "Discard" }));
    await waitFor(() => expect(screen.queryByRole("region", { name: /^Other draft comments/ })).not.toBeInTheDocument(), SLOW);
  }, 30_000);
});

describe("a place's suggested comment in Places to look", () => {
  const panel = () => screen.getByRole("tabpanel");
  const suggestion = () => within(panel()).queryByRole("region", { name: /^Suggested comment on/ });
  const offered = () => within(panel()).findByRole("region", { name: "Suggested comment on client.rs:2" }, SLOW);
  /** The retry review's overview with a suggested comment at each place: place 1's lines already hold Wooper's draft comment, place 2's none. */
  const suggesting = async () => {
    const { retryOverview } = await import("../fixtures");
    const overview = retryOverview();
    overview.places[0].suggested_comment = { body: "**question:** Should `delay` stop at the upload's timeout?" };
    overview.places[1].suggested_comment = { body: "**question:** Why five attempts?", line: 2 };
    return overview;
  };

  it("offers it under the place's code, and Add as draft makes it a draft comment card there with its actions", async () => {
    const host = renderReview({ overview: await suggesting() });
    await walkthrough();
    // Place 1 already has a draft comment on its lines, so it offers none.
    await within(panel()).findByRole("region", { name: "Draft comment on src/retry.rs:7 in Places to look" }, SLOW);
    expect(suggestion()).toBeNull();
    press("j");
    const card = await offered();
    expect(card).toHaveTextContent("Suggested comment · client.rs:2");
    expect(card.querySelector(".w-thread-body strong")).toHaveTextContent("question:");
    expect(card).toHaveTextContent("Why five attempts?");
    expect(follows(panel().querySelector(".place-code")!, card)).toBe(true);
    expect(within(card).getAllByRole("button").map((button) => button.textContent)).toEqual(["Add as draft", "Dismiss"]);

    fireEvent.click(within(card).getByRole("button", { name: "Add as draft" }));
    const draft = await within(panel()).findByRole("region", { name: "Draft comment on src/client.rs:2 in Places to look" }, SLOW);
    expect(draft).toHaveTextContent("Suggested by Wooper · draft comment · client.rs:2 · included");
    expect(headButtons(draft)).toEqual(["Leave out", "Edit", "Discard"]);
    expect(suggestion()).toBeNull();
    expect(host.calls("draft").filter((args) => args.length > 1)).toEqual([
      [RUN, "add", "src/client.rs", "RIGHT", "2", "**question:** Why five attempts?", "--from-place", "p2"],
    ]);
    // The decision's corner says what the change did, as the Comment box does once it saves.
    expect(await findStatus(document.querySelector<HTMLElement>(".decide-corner")!, SLOW)).toHaveTextContent(
      "Added the suggested comment on client.rs:2 as a draft. It goes out only when you submit the review.",
    );
    // Discarding the draft offers the suggestion again.
    fireEvent.click(within(draft).getByRole("button", { name: "Discard" }));
    expect(await offered()).toBeInTheDocument();
  }, 30_000);

  it("Dismiss hides it for the review, through wooper draft dismiss", async () => {
    const host = renderReview({ overview: await suggesting() });
    await walkthrough();
    press("j");
    fireEvent.click(within(await offered()).getByRole("button", { name: "Dismiss" }));
    await waitFor(() => expect(suggestion()).toBeNull(), SLOW);
    expect(host.calls("draft").filter((args) => args.length > 1)).toEqual([[RUN, "dismiss", "p2"]]);
    expect(await findStatus(document.querySelector<HTMLElement>(".decide-corner")!, SLOW)).toHaveTextContent("Dismissed the suggested comment on client.rs:2.");
    expect(panel()).toHaveTextContent("No draft comment here.");
  }, 30_000);

  it("shows nothing at a place whose lines get a draft comment from elsewhere", async () => {
    const host = renderReview({ overview: await suggesting() });
    await walkthrough();
    press("j");
    await offered();
    host.changeFromElsewhere(RUN, "add", "src/client.rs", "RIGHT", "3", "Why not three?");
    await within(panel()).findByRole("region", { name: "Draft comment on src/client.rs:3 in Places to look" }, SLOW);
    expect(suggestion()).toBeNull();
  }, 30_000);
});

/** The walkthrough's sections, by part, in order, for the retry review with its calls and co-change files. */
const PARTS = ["explainer", "description", "places", "calls", "checked", "co-change", "layers"];
/** Each section's fold as open or folded, in PARTS order. */
const folds = () => PARTS.map((part) => `${part} ${sectionFold(part).getAttribute("aria-expanded") === "true" ? "open" : "folded"}`);
const body = (part: string) => document.getElementById(sectionFold(part).getAttribute("aria-controls")!)!;

describe("the PR's description at the top of the walkthrough", () => {
  it("shows the description as Markdown under the verdict and About this PR, with no summary section after it", async () => {
    renderReview();
    await walkthrough();
    const description = screen.getByRole("region", { name: "Description" });
    expect(follows(screen.getByRole("region", { name: "Verdict" }), description)).toBe(true);
    expect(follows(screen.getByRole("region", { name: "About this PR" }), description)).toBe(true);
    expect(within(description).getByRole("heading", { name: "Why" })).toBeInTheDocument();
    expect(within(description).getByText("3").tagName).toBe("STRONG");
    expect(within(description).getAllByRole("listitem").map((item) => item.textContent)).toEqual(["Adds RetryPolicy, which waits twice as long before each try.", "The client tries 5 times."]);
    expect(sectionFold("description")).toHaveTextContent(/^Description \d+ words$/);
    // The verdict keeps Wooper's reason.
    expect(screen.getByRole("region", { name: "Verdict" })).toHaveTextContent("The policy is small and its tests pass.");

    expect(screen.queryByRole("region", { name: "Wooper's summary" })).toBeNull();
  }, 30_000);

  it("cuts a long description to about 8 lines, which Show all opens and Show less cuts again", async () => {
    // jsdom lays nothing out: the description runs past its cut.
    const height = (name: "scrollHeight" | "clientHeight", value: number) => {
      const old = Object.getOwnPropertyDescriptor(Element.prototype, name)!;
      Object.defineProperty(Element.prototype, name, {
        configurable: true,
        get(this: Element) {
          return this.classList.contains("walk-description") ? value : old.get!.call(this);
        },
      });
      return () => Object.defineProperty(Element.prototype, name, old);
    };
    const undo = [height("scrollHeight", 400), height("clientHeight", 160)];
    try {
      renderReview();
      await walkthrough();
      const more = await screen.findByRole("button", { name: "Show all" }, SLOW);
      const text = document.getElementById(more.getAttribute("aria-controls")!)!;
      expect(text).toHaveClass("walk-description");
      expect(text).toHaveAttribute("data-clip");
      expect(more).toHaveAttribute("aria-expanded", "false");
      fireEvent.click(more);
      expect(text).not.toHaveAttribute("data-clip");
      expect(more).toHaveAttribute("aria-expanded", "true");
      expect(more).toHaveTextContent("Show less");
      fireEvent.click(more);
      expect(text).toHaveAttribute("data-clip");
      expect(more).toHaveTextContent("Show all");
    } finally {
      undo.forEach((restore) => restore());
    }
  }, 30_000);

  it("shows a short description whole, with no Show all", async () => {
    renderReview();
    await walkthrough();
    await screen.findByRole("heading", { name: "Why" });
    expect(screen.queryByRole("button", { name: "Show all" })).not.toBeInTheDocument();
  }, 30_000);

  it("says No description when the PR has none", async () => {
    renderReview({ description: "  " });
    await walkthrough();
    const description = screen.getByRole("region", { name: "Description" });
    expect(description).toHaveTextContent("No description.");
    expect(sectionFold("description")).toHaveTextContent(/^Description none$/);
  }, 30_000);
});

describe("the overview's parts beyond the places", () => {
  it("shows Undo and Can break as two labeled lines in their own section under the description", async () => {
    renderReview({ overview: retryOverviewWithExtras() });
    await walkthrough();
    const risk = screen.getByRole("region", { name: "Undo · Can break" });
    expect(follows(screen.getByRole("region", { name: "Description" }), risk)).toBe(true);
    expect([...risk.querySelectorAll("dl > div")].map((row) => row.textContent)).toEqual([
      "UndoEasy — a revert puts the fixed loop back; nothing is stored.",
      "Can breakUploads from src/client.rs only; downloads keep their own loop.",
    ]);
    fireEvent.click(sectionFold("risk"));
    expect(sectionFold("risk")).toHaveTextContent(/^Undo · Can break Easy to undo$/);
  }, 30_000);

  it("shows only the line the overview has", async () => {
    const { undo: _, ...canBreakOnly } = retryOverviewWithExtras();
    renderReview({ overview: canBreakOnly });
    await walkthrough();
    const risk = screen.getByRole("region", { name: "Undo · Can break" });
    expect([...risk.querySelectorAll("dt")].map((dt) => dt.textContent)).toEqual(["Can break"]);
  }, 30_000);

  it("says To check: under each gap that says how, and nothing under an older one-line gap", async () => {
    renderReview({ overview: retryOverviewWithExtras() });
    await walkthrough();
    fireEvent.click(sectionFold("checked"));
    const gaps = [...document.querySelectorAll('[data-kind="not"] li')];
    expect(gaps.map((li) => li.textContent)).toEqual([
      "–Didn't run the upload integration suite",
      "–Waits past the upload's 30 s timeout: the sandbox has no slow server.To check: Run cargo test -p client -- --ignored slow_server against a server that answers 503 for a minute, and watch for the 30 s timeout.",
    ]);
    expect(sectionFold("checked")).toHaveTextContent("Checked 1 thing · 2 not checked");
  }, 30_000);

  it("draws a review without these parts with no undo lines, no stack map, and About this PR saying it has no explainer", async () => {
    renderReview();
    await walkthrough();
    expect(screen.queryByRole("region", { name: "Undo · Can break" })).toBeNull();
    expect(screen.queryByRole("region", { name: "Stack" })).toBeNull();
    expect(screen.getByRole("region", { name: "About this PR" })).toHaveTextContent(NO_EXPLAINER);
    expect(document.querySelector(".walk-how")).toBeNull();
  }, 30_000);
});

describe("folding the walkthrough's sections", () => {
  it("starts every section open but what Wooper checked and didn't", async () => {
    renderReview();
    await walkthrough();
    expect(folds()).toEqual(["explainer open", "description open", "places open", "calls open", "checked folded", "co-change open", "layers open"]);
  }, 30_000);

  it("folds and opens each section from its title, which says what it holds while folded", async () => {
    renderReview();
    await walkthrough();
    for (const part of PARTS) {
      const fold = sectionFold(part);
      const open = fold.getAttribute("aria-expanded") === "true";
      // A native button inside the section's heading, so Enter and Space work; npm run check:webkit presses them.
      expect(fold.tagName).toBe("BUTTON");
      expect(fold).toHaveAttribute("type", "button");
      expect(fold.closest("h3")).not.toBeNull();
      fireEvent.click(fold);
      expect(fold, part).toHaveAttribute("aria-expanded", open ? "false" : "true");
      if (open) expect(body(part), part).not.toBeVisible();
      else expect(body(part), part).toBeVisible();
      fireEvent.click(fold);
      expect(fold, part).toHaveAttribute("aria-expanded", open ? "true" : "false");
    }
    fireEvent.click(sectionFold("places"));
    expect(sectionFold("places")).toHaveTextContent(/^Places to look 2$/);
    fireEvent.click(sectionFold("layers"));
    expect(sectionFold("layers")).toHaveTextContent(/^The change, layer by layer 2 files in 2 layers · 0 read$/);
    fireEvent.click(sectionFold("calls"));
    expect(sectionFold("calls")).toHaveTextContent(/^Calls before and after A failed upload$/);
    fireEvent.click(sectionFold("co-change"));
    expect(sectionFold("co-change")).toHaveTextContent(/^Files that usually change with these 1 file$/);
  }, 30_000);

  it("keeps each section open or folded for every review while the page stays loaded", async () => {
    const host = renderReview();
    await walkthrough();
    fireEvent.click(sectionFold("places"));
    fireEvent.click(sectionFold("checked"));
    fireEvent.click(sectionFold("layers"));
    host.open(`/reviews/${NAME_RUN}`);
    await waitFor(() => expect(screen.getByRole("region", { name: "Verdict" })).not.toHaveTextContent("Review 1 · 2252c0f"), SLOW);
    expect(sectionFold("places")).toHaveAttribute("aria-expanded", "false");
    expect(sectionFold("checked")).toHaveAttribute("aria-expanded", "true");
    expect(sectionFold("layers")).toHaveAttribute("aria-expanded", "false");
    expect(sectionFold("description")).toHaveAttribute("aria-expanded", "true");
    host.open(`/reviews/${RUN}`);
    await waitFor(() => expect(screen.getByRole("region", { name: "Verdict" })).toHaveTextContent("Review 1 · 2252c0f"), SLOW);
    expect(folds()).toEqual(["explainer open", "description open", "places folded", "calls open", "checked open", "co-change open", "layers folded"]);
  }, 30_000);

  it("opens Places to look on j, and the layers when the navigator opens a layer or a place", async () => {
    renderReview();
    const nav = await walkthrough();
    fireEvent.click(sectionFold("places"));
    press("j");
    expect(sectionFold("places")).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("tab", { name: /Five attempts/ })).toHaveAttribute("aria-selected", "true");
    fireEvent.click(sectionFold("layers"));
    fireEvent.click(within(nav).getByRole("button", { name: /^2 · The client uses it/ }));
    expect(sectionFold("layers")).toHaveAttribute("aria-expanded", "true");
    fireEvent.click(sectionFold("layers"));
    fireEvent.click(within(nav).getByRole("button", { name: /^1The delay doubles/ }));
    expect(sectionFold("layers")).toHaveAttribute("aria-expanded", "true");
  }, 30_000);
});

function renderReview(...args: Parameters<typeof openReview> extends [string, ...infer Rest] ? Rest : never) {
  return openReview(RUN, ...args);
}
