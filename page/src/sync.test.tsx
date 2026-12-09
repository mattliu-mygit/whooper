import { fireEvent as dom, screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { describe, expect, it } from "vitest";
import * as fixtures from "./fixtures";
import { renderWithFakeHost } from "./test/connect";
import { ago } from "./text";

// Solid applies updates in a microtask, so each event is followed by flush() to see its effect.
const fireEvent = {
  click: (element: Element) => (dom.click(element), flush()),
};

const CACHE_RUN = "20310727T010246Z-101";
const CACHE = "refactor(cache): separate the cache configuration";
/** The line beside Sync, or null when there is none. */
const syncLine = () => document.querySelector(".w-sync-line");
const minutesAgo = (minutes: number) => new Date(Date.now() - minutes * 60_000).toISOString();

/** The fixture's status with its last sync ended minutes ago. */
function syncedAgo(minutes: number) {
  const sync = fixtures.status().sync!;
  return { sync: { ...sync, last: { ...sync.last!, ended_at: minutesAgo(minutes) } } };
}

describe("Sync in the tab header", () => {
  it("says when the last sync ran, says Syncing 7 PRs… at once, then what the sync did, and moves a merged PR's review to Done", async () => {
    const host = renderWithFakeHost({ openOnReady: "/", status: syncedAgo(3), syncMerged: [CACHE_RUN] });
    const ready = await screen.findByRole("list", { name: "Ready to approve" });
    expect(within(ready).getByText(CACHE)).toBeInTheDocument();
    expect(syncLine()).toHaveTextContent("Synced 3 min ago");

    fireEvent.click(screen.getByRole("button", { name: "Sync" }));
    // Before the host answers, the page says what runs and holds only Sync.
    expect(screen.getByText("Syncing 7 PRs…")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Sync" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Poll now" })).toBeEnabled();

    expect(await screen.findByText("Synced: 1 merged and skipped")).toBeInTheDocument();
    await waitFor(() => expect(syncLine()).toHaveTextContent("Synced just now"));
    expect(screen.getByRole("button", { name: "Sync" })).toBeEnabled();
    expect(host.calls("sync")).toEqual([[]]);
    const done = await screen.findByRole("list", { name: "Done" });
    expect(within(done).getByText(CACHE)).toBeInTheDocument();
    expect(within(done).getByText(/^widgets#101 · @alex · merged( · .*)?$/)).toBeInTheDocument();
  });

  it("says Failed and why when the sync fails, and a PR's new commits show in its row", async () => {
    renderWithFakeHost({ openOnReady: "/", refuse: (action) => (action === "sync" ? "whooper-sync: gh: Bad credentials (HTTP 401)" : null) });
    const look = await screen.findByRole("list", { name: "Needs a look" });
    expect(within(look).getByText(/^widgets#107 · @jordan · 2 findings · 3 new commits since review( · .*)?$/)).toBeInTheDocument();
    await waitFor(() => expect(screen.getByRole("button", { name: "Sync" })).toBeEnabled());
    fireEvent.click(screen.getByRole("button", { name: "Sync" }));
    const failed = await screen.findByRole("alert");
    expect(failed).toHaveTextContent("Failed: whooper-sync: gh: Bad credentials (HTTP 401)");
    expect(screen.getByRole("button", { name: "Sync" })).toBeEnabled();
  });

  it("says in a row and on its review that a rebase which changed no code keeps the review", async () => {
    const status = fixtures.status();
    const run = "20310727T011502Z-107";
    const rebased = { head_sha: "c83d20e7f6a1", reviewed_head: "f1abd4c90b2e", merge_base: "9e0d1c2b3a4f", at: "2031-07-26T19:00:00-07:00", by: "sync" as const };
    const reviews = status.reviews.map((review) => (review.run_id === run ? { ...review, new_commits: 3, rebased } : review));
    // whooper-status words the row's line.
    const items = status.items!.map((item) =>
      item.id === run ? { ...item, detail: "widgets#107 · @jordan · 2 findings · rebased, no code change · review from 6:31 PM still applies" } : item
    );
    renderWithFakeHost({ openOnReady: "/", status: { reviews, items } });
    const look = await screen.findByRole("list", { name: "Needs a look" });
    expect(
      within(look).getByText(/^widgets#107 · @jordan · 2 findings · rebased, no code change · review from 6:31 PM still applies( · .*)?$/)
    ).toBeInTheDocument();
    fireEvent.click(within(look).getByText("fix(store): make writers honor version constraints"));
    const note = (await screen.findByText("Rebased, no code change")).closest("[role=note]");
    expect(note).toHaveTextContent("this review of f1abd4c still applies at c83d20e, where Submit posts it.");
    expect(screen.queryByText("New commits since this review")).not.toBeInTheDocument();
  }, 30_000);

  it("says on a review that its base changed since it was queued", async () => {
    const run = "20310727T011502Z-107";
    const note = "Base changed since queued: #106 merged, now based on main";
    renderWithFakeHost({
      openOnReady: `/reviews/${run}`,
      shown: { [run]: { run: { repo: "sample-org/widgets", pr: 107, base_change: { note } } } },
    });
    expect((await screen.findByText(note)).closest("[role=note]")).toBeInTheDocument();
  });

  it("says Not synced yet before the first sync", async () => {
    renderWithFakeHost({ openOnReady: "/", status: { sync: { last: null, to_ask: 0 } } });
    await screen.findByRole("list", { name: "Ready to approve" });
    expect(syncLine()).toHaveTextContent("Not synced yet");
  });

  it("says nothing beside Sync for an older Whooper, whose status has no sync", async () => {
    renderWithFakeHost({ openOnReady: "/", status: { sync: undefined } });
    await screen.findByRole("list", { name: "Ready to approve" });
    expect(syncLine()).toBeNull();
    expect(screen.getByRole("button", { name: "Sync" })).toBeInTheDocument();
  });

  it("edits the two sync settings in the Settings tab", async () => {
    const host = renderWithFakeHost({ openOnReady: "/settings" });
    const form = await screen.findByRole("form", { name: "Whooper settings" });
    const group = await within(form).findByRole("group", { name: "Sync with GitHub" });
    await waitFor(() => expect(within(group).getByLabelText(/^Sync every/)).toHaveValue(15));
    const closed = within(group).getByLabelText("Skip reviews of closed pull requests");
    expect(closed).toBeChecked();
    fireEvent.click(closed);
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(host.calls("save-settings")).toEqual([[JSON.stringify({ sync: { skip_closed: false } })]]));
  });

  it("words how long ago the last sync ran", () => {
    const now = new Date("2031-07-27T15:00:00-07:00");
    expect(ago("2031-07-27T14:59:30-07:00", now)).toBe("just now");
    expect(ago("2031-07-27T14:57:00-07:00", now)).toBe("3 min ago");
    expect(ago("2031-07-27T12:30:00-07:00", now)).toBe("2 h ago");
    expect(ago("2031-07-25T12:30:00-07:00", now)).toBe("on Jul 25");
  });
});
