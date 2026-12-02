import { fireEvent as dom, screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { describe, expect, it } from "vitest";
import * as fixtures from "./fixtures";
import type { NextReview } from "./protocol";
import { renderWithFakeHost } from "./test/connect";

// A re-review or follow-up a sync queued for a review's PR, after new commits changed its code: rows
// and the review's header say when it starts, Start now starts it, and Sync starts every one.

const click = (element: Element) => (dom.click(element), flush());

const RUN = "20310727T011502Z-107";
const TITLE = "fix(store): make writers honor version constraints";
const LINE = "widgets#107 · @jordan · 2 findings · 3 new commits since review";

/** The fixture's status with PR 107's re-review queued for the next round at 10:00, as whooper-status words it. */
function queued(fields: Partial<NextReview> = {}) {
  const status = fixtures.status();
  const next: NextReview = {
    kind: "re-review",
    head_sha: "c83d20e7f6a1",
    start: "scheduled",
    ahead: 0,
    starts_at: "2031-07-28T10:00:00-07:00",
    words: "re-review queued · starts at 10:00",
    can_start: true,
    ...fields,
  };
  const reviews = status.reviews.map((review) => (review.run_id === RUN ? { ...review, next_review: next } : review));
  const items = status.items!.map((item) =>
    item.id === RUN ? { ...item, detail: `${LINE} · ${next.words}`, actions: [...(item.actions ?? []), ...(next.can_start ? ["start-now"] : [])] } : item,
  );
  return { reviews, items };
}

const said = (text: string | RegExp) => waitFor(() => expect(screen.getByRole("status")).toHaveTextContent(text));
const rowLine = (list: HTMLElement) => list.querySelector(`[data-row="${RUN}"] .w-row-detail`);

describe("queued re-reviews", () => {
  it("say in their row when they start, and the row's Start now starts one now", async () => {
    const host = renderWithFakeHost({ openOnReady: "/", status: queued(), userStart: { start: "started" } });
    const look = await screen.findByRole("list", { name: "Needs a look" });
    expect(rowLine(look)).toHaveTextContent(new RegExp(`^${LINE} · re-review queued · starts at 10:00`));
    click(within(look).getByRole("button", { name: `Actions for ${TITLE}` }));
    click(await screen.findByRole("menuitem", { name: "Start now" }));
    await said(`Started a queued review of “${TITLE}”.`);
    expect(host.calls("start-now")).toEqual([[RUN]]);
    await waitFor(() => expect(rowLine(look)).toHaveTextContent(new RegExp(`^${LINE} · re-review starting…`)));
    // Once asked, the row offers no Start now.
    click(within(look).getByRole("button", { name: `Actions for ${TITLE}` }));
    await screen.findByRole("menuitem", { name: "Open" });
    expect(screen.queryByRole("menuitem", { name: "Start now" })).toBeNull();
  });

  it("offer no Start now while the day's limit holds them", async () => {
    const words = "re-review queued · 3 reviews of this PR today, so it starts tomorrow";
    renderWithFakeHost({ openOnReady: "/", status: queued({ start: "held", starts_at: null, words, can_start: false }) });
    const look = await screen.findByRole("list", { name: "Needs a look" });
    expect(rowLine(look)).toHaveTextContent(`${LINE} · ${words}`);
    click(within(look).getByRole("button", { name: `Actions for ${TITLE}` }));
    await screen.findByRole("menuitem", { name: "Open" });
    expect(screen.queryByRole("menuitem", { name: "Start now" })).toBeNull();
  });

  it("show in the review's header with Start now", async () => {
    const host = renderWithFakeHost({ openOnReady: `/reviews/${RUN}`, status: queued(), userStart: { start: "waits", ahead: 1 } });
    const note = (await screen.findByText("Re-review queued · starts at 10:00")).closest("[role=note]") as HTMLElement;
    expect(note).toHaveTextContent("Re-review queued · starts at 10:00 · it reviews the pull request at c83d20e.");
    click(within(note).getByRole("button", { name: "Start now" }));
    expect(await screen.findByText("Queued a re-review; it starts as a slot frees.")).toBeInTheDocument();
    expect(host.calls("start-now")).toEqual([[RUN]]);
    await waitFor(() => expect(screen.getByText("Re-review queued · starts when a review finishes (1 ahead)")).toBeInTheDocument());
    expect(screen.queryByRole("button", { name: "Start now" })).toBeNull();
  }, 30_000);
});

describe("Sync", () => {
  it("starts the queued re-reviews and says so", async () => {
    const host = renderWithFakeHost({ openOnReady: "/", status: queued(), userStart: { start: "started" } });
    const look = await screen.findByRole("list", { name: "Needs a look" });
    await waitFor(() => expect(screen.getByRole("button", { name: "Sync" })).toBeEnabled());
    click(screen.getByRole("button", { name: "Sync" }));
    expect(await screen.findByText(/^Synced: nothing changed; \d+ open PRs · started 1 re-review$/)).toBeInTheDocument();
    expect(host.calls("sync")).toEqual([[]]);
    await waitFor(() => expect(rowLine(look)).toHaveTextContent(new RegExp(`^${LINE} · re-review starting…`)));
  });

  it("says the queued re-reviews wait while Whooper is paused", async () => {
    renderWithFakeHost({ openOnReady: "/", status: queued() });
    const look = await screen.findByRole("list", { name: "Needs a look" });
    await waitFor(() => expect(screen.getByRole("button", { name: "Pause" })).toBeEnabled());
    click(screen.getByRole("button", { name: "Pause" }));
    await screen.findByRole("button", { name: "Resume" });
    await waitFor(() => expect(screen.getByRole("button", { name: "Sync" })).toBeEnabled());
    click(screen.getByRole("button", { name: "Sync" }));
    expect(await screen.findByText(/ · 1 re-review queued \(Whooper is paused\)$/)).toBeInTheDocument();
    await waitFor(() => expect(rowLine(look)).toHaveTextContent(new RegExp(`^${LINE} · re-review queued · Whooper is paused`)));
  });
});
