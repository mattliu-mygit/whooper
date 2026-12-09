import { fireEvent as dom, screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { describe, expect, it } from "vitest";
import * as fixtures from "./fixtures";
import type { QueuedReview, StatusItem, StatusReview, WhooperStatus } from "./protocol";
import { renderWithFakeHost } from "./test/connect";

// The reviews that start soon (whooper status's queued) show in Reviewing under the reviews that run,
// in the order they start, also for a PR whose newest review the user removed, and its header counts
// them apart; Start now starts one, and one that starts becomes the review's running row.

const click = (element: Element) => (dom.click(element), flush());
const headings = () => [...document.querySelectorAll(".w-section-title")].map((heading) => heading.textContent);
const rowLines = (list: HTMLElement) => [...list.querySelectorAll(".w-row-detail")].map((line) => line.textContent);

const RUNNING = "20310727T014000Z-120";
const LOOK = "20310727T011502Z-107";
/** PR 150's newest review, which the user posted as a comment and removed, so it is in Past reviews. */
const REMOVED = "20310726T100000Z-150";
const FOLLOW_UP = "feat(evals): register the studio in the shell header";

/** PR 150's posted and removed review, as whooper-status lists it: no item, so in Past reviews. */
function removedReview(fields: Partial<StatusReview> = {}): StatusReview {
  const running = fixtures.status().reviews.find((review) => review.run_id === RUNNING)!;
  return {
    ...running,
    run_id: REMOVED,
    pr: 150,
    title: FOLLOW_UP,
    author: "sam",
    url: "https://github.com/example-org/widgets/pull/150",
    started_at: "2031-07-26T10:00:00-07:00",
    ended_at: "2031-07-26T10:20:00-07:00",
    outcome: "reviewed",
    submitted: { event: "COMMENT", at: "2031-07-26T11:00:00-07:00" },
    removed_by_user: true,
    ...fields,
  };
}

function queued(pr: number, fields: Partial<QueuedReview>): QueuedReview {
  return {
    repo: "example-org/widgets",
    pr,
    kind: "follow-up",
    head_sha: "7e3952299338",
    title: null,
    author: null,
    url: `https://github.com/example-org/widgets/pull/${pr}`,
    reason: "The author pushed code changes after you posted your review's comments, so this run follows up on them.",
    run_id: null,
    start: "waits",
    ahead: 0,
    starts_at: null,
    words: "follow-up · starts when a review finishes",
    can_start: false,
    ...fields,
  };
}

/** PR 150's follow-up first in the running round's queue, PR 151's first review behind it, then PR
 * 107's re-review for the next round at 10:00, which Start now can start. */
const QUEUE: QueuedReview[] = [
  queued(150, { title: FOLLOW_UP, author: "sam", run_id: REMOVED }),
  queued(151, { kind: "first review", ahead: 1, words: "first review · starts when a review finishes (1 ahead)" }),
  queued(107, {
    kind: "re-review",
    title: "fix(store): make writers honor version constraints",
    author: "jordan",
    run_id: LOOK,
    start: "scheduled",
    starts_at: "2031-07-28T10:00:00-07:00",
    words: "re-review · starts at 10:00",
    can_start: true,
  }),
];

function status(queue: QueuedReview[] = QUEUE): Partial<WhooperStatus> {
  const base = fixtures.status();
  return { reviews: [...base.reviews, removedReview()], items: base.items, queued: queue };
}

describe("queued reviews in Reviewing", () => {
  it("show under the reviews that run, in the order they start, with the header counting them apart", async () => {
    const host = renderWithFakeHost({ openOnReady: "/", status: status() });
    const reviewing = await screen.findByRole("list", { name: "Reviewing" });
    await waitFor(() => expect(within(reviewing).getAllByRole("listitem")).toHaveLength(4));
    expect(rowLines(reviewing)).toEqual([
      "widgets#120 · @casey · reviewing since Jul 26 · Jul 26, 2031",
      "widgets#150 · @sam · follow-up · starts when a review finishes",
      "widgets#151 · first review · starts when a review finishes (1 ahead)",
      "widgets#107 · @jordan · re-review · starts at 10:00",
    ]);
    expect(within(reviewing).getByText(FOLLOW_UP)).toBeInTheDocument();
    // A PR Whooper never reviewed is named by its PR.
    expect(within(reviewing).getByText("example-org/widgets#151")).toBeInTheDocument();
    expect(headings()).toContain("Reviewing · 1 · 3 queued");
    // PR 107's review stays in Needs a look, beside its queued re-review.
    expect(within(screen.getByRole("list", { name: "Needs a look" })).getByText("fix(store): make writers honor version constraints")).toBeInTheDocument();
    // A queued row opens its PR on GitHub.
    click(within(reviewing).getByText(FOLLOW_UP));
    await waitFor(() => expect(host.opened).toEqual(["https://github.com/example-org/widgets/pull/150"]));
  });

  it("count queued alone while none runs", async () => {
    const base = fixtures.status();
    const reviews = [...base.reviews.filter((review) => review.run_id !== RUNNING), removedReview()];
    const items = base.items!.filter((item) => item.id !== RUNNING);
    renderWithFakeHost({ openOnReady: "/", status: { reviews, items, queued: QUEUE.slice(0, 2) } });
    await screen.findByRole("list", { name: "Reviewing" });
    expect(headings()).toContain("Reviewing · 2 queued");
  });

  it("offer Start now only while it can start, and it starts one", async () => {
    const host = renderWithFakeHost({ openOnReady: "/", status: status(), userStart: { start: "started" } });
    const reviewing = await screen.findByRole("list", { name: "Reviewing" });
    // PR 150's follow-up waits in the running round's queue, which starts it anyway.
    click(await within(reviewing).findByRole("button", { name: `Actions for ${FOLLOW_UP}` }));
    await screen.findByRole("menuitem", { name: "Open" });
    expect(screen.queryByRole("menuitem", { name: "Start now" })).toBeNull();
    dom.keyDown(document.activeElement ?? document.body, { key: "Escape" });
    flush();
    const row = reviewing.querySelector('[data-row="queued:example-org/widgets#107"]') as HTMLElement;
    click(within(row).getByRole("button", { name: /^Actions for / }));
    click(await screen.findByRole("menuitem", { name: "Start now" }));
    await waitFor(() => expect(host.calls("start-now")).toEqual([[LOOK]]));
    await waitFor(() => expect(row.querySelector(".w-row-detail")).toHaveTextContent("widgets#107 · @jordan · re-review starting…"));
  });

  it("say when a follow-up a sync queued starts once its PR settles, and Start now starts it at once", async () => {
    const settling = queued(152, {
      kind: "follow-up",
      title: "fix(api): retry the upload",
      author: "alice",
      run_id: "20310726T090000Z-152",
      when: "next-round",
      start: "settles",
      starts_at: "2031-07-27T15:47:00-07:00",
      words: "follow-up · waits for activity to settle · starts after 3:47 PM",
      can_start: true,
    });
    const host = renderWithFakeHost({ openOnReady: "/", status: status([...QUEUE, settling]), userStart: { start: "started" } });
    const reviewing = await screen.findByRole("list", { name: "Reviewing" });
    const row = (await waitFor(() => reviewing.querySelector('[data-row="queued:example-org/widgets#152"]'))) as HTMLElement;
    expect(row.querySelector(".w-row-detail")).toHaveTextContent("widgets#152 · @alice · follow-up · waits for activity to settle · starts after 3:47 PM");
    click(within(row).getByRole("button", { name: /^Actions for / }));
    click(await screen.findByRole("menuitem", { name: "Start now" }));
    await waitFor(() => expect(host.calls("start-now")).toEqual([["20310726T090000Z-152"]]));
  });

  it("become the review's running row once one starts", async () => {
    const host = renderWithFakeHost({ openOnReady: "/", status: status() });
    const reviewing = await screen.findByRole("list", { name: "Reviewing" });
    await waitFor(() => expect(headings()).toContain("Reviewing · 1 · 3 queued"));
    // PR 150's follow-up starts: its run is the PR's newest review, which runs, and leaves the queue.
    const base = fixtures.status();
    const started = "20310727T020000Z-150";
    const review: StatusReview = removedReview({
      run_id: started,
      started_at: "2031-07-26T19:00:00-07:00",
      ended_at: null,
      outcome: "running",
      submitted: null,
      removed_by_user: false,
    });
    const item: StatusItem = {
      ...base.items!.find((i) => i.id === RUNNING)!,
      id: started,
      title: FOLLOW_UP,
      detail: "widgets#150 · @sam · follow-up · reviewing since Jul 26",
      updated_at: "2031-07-26T19:00:00-07:00",
      route: `/reviews/${started}`,
    };
    host.setStatus({ reviews: [review, ...base.reviews, removedReview()], items: [item, ...base.items!], queued: QUEUE.slice(1) });
    await waitFor(() => expect(headings()).toContain("Reviewing · 2 · 2 queued"));
    expect(rowLines(reviewing)).toEqual([
      "widgets#150 · @sam · follow-up · reviewing since Jul 26 · Jul 26, 2031",
      "widgets#120 · @casey · reviewing since Jul 26 · Jul 26, 2031",
      "widgets#151 · first review · starts when a review finishes (1 ahead)",
      "widgets#107 · @jordan · re-review · starts at 10:00",
    ]);
    expect(reviewing.querySelector('[data-row="queued:example-org/widgets#150"]')).toBeNull();
  });
});
