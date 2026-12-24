import { fireEvent as dom, screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { describe, expect, it } from "vitest";
import * as fixtures from "./fixtures";
import { renderWithFakeHost } from "./test/connect";
import { ago } from "./text";
import { getStatus } from "./test/status";

// Solid applies updates in a microtask, so each event is followed by flush() to see its effect.
const fireEvent = {
  click: (element: Element) => (dom.click(element), flush()),
};

const CACHE_RUN = "20310727T010246Z-101";
/** What whooper check prints while whooper-run isn't running. */
const NOT_RUNNING = "whooper-check: whooper run is not running, so no round starts; Start in Prompting Time, or bin/whooper run, starts it";
const CACHE = "refactor(cache): separate the cache configuration";
/** The line that says when the last sync ran, or null when there is none. */
const syncLine = () => document.querySelector(".w-sync-line");
/** The details lines of the rows in list, as each reads. */
const rowDetails = (list: HTMLElement) => [...list.querySelectorAll(".w-row-detail")].map((line) => line.textContent);
const minutesAgo = (minutes: number) => new Date(Date.now() - minutes * 60_000).toISOString();

/** The fixture's status with its last sync ended minutes ago. */
function syncedAgo(minutes: number) {
  const sync = fixtures.status().sync!;
  return { sync: { ...sync, last: { ...sync.last!, ended_at: minutesAgo(minutes) } } };
}

describe("Check now in the tab header", () => {
  it("runs a whole round, says each step on the button and its line, then what the round started, and its sync moves a merged PR's review to Done", async () => {
    // Each step of the fake round waits for the test to let it go on.
    const go: Record<string, () => void> = {};
    const wait = (action: string, args: string[]) =>
      action === "check" ? new Promise<void>((resolve) => (go[args[0]] = resolve)) : undefined;
    const host = renderWithFakeHost({
      openOnReady: "/",
      status: syncedAgo(3),
      syncMerged: [CACHE_RUN],
      wait,
      checked: "2 reviews started, 1 queued until its PR settles",
    });
    const ready = await screen.findByRole("list", { name: "Ready to approve" });
    expect(within(ready).getByText(CACHE)).toBeInTheDocument();
    expect(syncLine()).toHaveTextContent("Synced 3 min ago");
    expect(screen.queryByRole("button", { name: "Sync" })).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "Check now" }));
    // Before the host answers, the page says the first step, and holds only Check now.
    expect(screen.getByRole("button", { name: "Checking GitHub…" })).toBeDisabled();
    expect(getStatus()).toHaveTextContent("Checking GitHub…");
    await waitFor(() => expect(screen.getByRole("button", { name: "Pause" })).toBeEnabled());
    for (const [step, words] of [
      ["sync", "Fetching requests…"],
      ["fetch", "Reading Slack…"],
      ["poll", "Starting reviews…"],
    ]) {
      await waitFor(() => expect(go[step]).toBeDefined());
      go[step]();
      expect(await screen.findByRole("button", { name: words })).toBeDisabled();
      expect(getStatus()).toHaveTextContent(words);
    }
    await waitFor(() => expect(go.start).toBeDefined());
    go.start();

    expect(await screen.findByText("2 reviews started, 1 queued until its PR settles")).toBeInTheDocument();
    expect(await screen.findByRole("button", { name: "Check now" })).toBeEnabled();
    await waitFor(() => expect(syncLine()).toHaveTextContent("Synced just now"));
    expect(host.calls("check")).toEqual([[]]);
    expect(host.calls("sync")).toEqual([]);
    const done = await screen.findByRole("list", { name: "Done" });
    expect(within(done).getByText(CACHE)).toBeInTheDocument();
    expect(rowDetails(done)).toContainEqual(expect.stringMatching(/^widgets#101 · @alex · merged( · .*)?$/));
  });

  it("shows the step of a round that already runs, and says so when pressed", async () => {
    const running = { running: true, started_at: minutesAgo(1), step: "poll" as const, reviewing: [] };
    // whooper check starts no other round and says what the one that runs started.
    const host = renderWithFakeHost({ openOnReady: "/", status: { round: running }, checked: "A round was already running: 1 review started" });
    await screen.findByRole("list", { name: "Ready to approve" });
    const button = await screen.findByRole("button", { name: "Reading Slack…" });
    expect(button).toBeEnabled();
    fireEvent.click(button);
    expect(await screen.findByText("A round was already running: 1 review started")).toBeInTheDocument();
    expect(host.calls("check")).toEqual([[]]);
  });

  it("checks beside a round that runs its reviews, saying each step from the first, then what the check added", async () => {
    const go: Record<string, () => void> = {};
    const wait = (action: string, args: string[]) =>
      action === "check" ? new Promise<void>((resolve) => (go[args[0]] = resolve)) : undefined;
    const running = { running: true, started_at: minutesAgo(5), step: "reviews" as const, reviewing: ["sample-org/widgets#101"] };
    const host = renderWithFakeHost({ openOnReady: "/", status: { round: running }, wait, checked: "Checked while a round runs: 1 review started" });
    await screen.findByRole("list", { name: "Ready to approve" });
    fireEvent.click(await screen.findByRole("button", { name: "Check now" }));
    // The round runs its reviews, and the check beside them starts at its first step.
    expect(screen.getByRole("button", { name: "Checking GitHub…" })).toBeDisabled();
    for (const [step, words] of [
      ["sync", "Fetching requests…"],
      ["fetch", "Reading Slack…"],
      ["poll", "Starting reviews…"],
    ]) {
      await waitFor(() => expect(go[step]).toBeDefined());
      go[step]();
      expect(await screen.findByRole("button", { name: words })).toBeDisabled();
    }
    await waitFor(() => expect(go.start).toBeDefined());
    go.start();
    expect(await screen.findByText("Checked while a round runs: 1 review started")).toBeInTheDocument();
    expect(await screen.findByRole("button", { name: "Check now" })).toBeEnabled();
    expect(host.calls("check")).toEqual([[]]);
  });

  it("says Failed and why when the check fails, and a PR's new commits show in its row", async () => {
    renderWithFakeHost({
      openOnReady: "/",
      refuse: (action) => (action === "check" ? "whooper-check: the Slack poll failed; whooper run tries again next round" : null),
    });
    const look = await screen.findByRole("list", { name: "Needs a look" });
    expect(rowDetails(look)).toContainEqual(expect.stringMatching(/^widgets#107 · @jordan · 2 findings · 3 new commits since review( · .*)?$/));
    fireEvent.click(screen.getByRole("button", { name: "Check now" }));
    const failed = await screen.findByRole("alert");
    expect(failed).toHaveTextContent("Failed: whooper-check: the Slack poll failed; whooper run tries again next round");
    expect(screen.getByRole("button", { name: "Check now" })).toBeEnabled();
  });

  it("says Whooper isn't running with Start, which asks Prompting Time to start it and checks once it runs", async () => {
    let running = false;
    const host = renderWithFakeHost({
      openOnReady: "/",
      checked: "2 reviews started",
      refuse: (action) => (action === "check" && !running ? NOT_RUNNING : null),
      // whooper-run takes run.lock a moment after Prompting Time starts it, so a check at once still
      // finds it not running.
      start: () => {
        setTimeout(() => (running = true), 400);
        return null;
      },
    });
    await screen.findByRole("list", { name: "Needs a look" });
    fireEvent.click(screen.getByRole("button", { name: "Check now" }));
    expect(await screen.findByText("Whooper isn't running.")).toBeInTheDocument();
    expect(screen.queryByRole("alert")).toBeNull();
    expect(host.starts()).toBe(0);
    fireEvent.click(screen.getByRole("button", { name: "Start" }));
    expect(screen.getByRole("button", { name: "Starting Whooper…" })).toBeDisabled();
    expect(await screen.findByText("2 reviews started", undefined, { timeout: 3000 })).toBeInTheDocument();
    expect(host.starts()).toBe(1);
    // The first check, then at least one while whooper-run had not taken run.lock, then the one that ran.
    expect(host.calls("check").length).toBeGreaterThanOrEqual(3);
    expect(screen.queryByRole("button", { name: "Start" })).toBeNull();
    expect(screen.getByRole("button", { name: "Check now" })).toBeEnabled();
  });

  it("says Failed and why when Prompting Time does not start Whooper, and checks nothing more", async () => {
    const host = renderWithFakeHost({
      openOnReady: "/",
      refuse: (action) => (action === "check" ? NOT_RUNNING : null),
      start: () => "Prompting Time did not start Whooper: Missing gh.",
    });
    await screen.findByRole("list", { name: "Needs a look" });
    fireEvent.click(screen.getByRole("button", { name: "Check now" }));
    fireEvent.click(await screen.findByRole("button", { name: "Start" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Failed: Prompting Time did not start Whooper: Missing gh.");
    expect(host.starts()).toBe(1);
    expect(host.calls("check")).toEqual([[]]);
    expect(screen.getByRole("button", { name: "Check now" })).toBeEnabled();
  });

  it("says in a row and on its review that a rebase which changed no code keeps the review", async () => {
    const status = fixtures.status();
    const run = "20310727T011502Z-107";
    const rebased = { head_sha: "c83d20e7f6a1", reviewed_head: "f1abd4c90b2e", merge_base: "9e0d1c2b3a4f", at: "2031-07-26T19:00:00-07:00", by: "sync" as const };
    const reviews = status.reviews.map((review) => (review.run_id === run ? { ...review, new_commits: 3, rebased } : review));
    // whooper-status words the row's line.
    const items = status.items!.map((item) =>
      item.id === run ? { ...item, detail: "widgets#107 · @jordan · 2 findings · rebased, no code change" } : item
    );
    renderWithFakeHost({ openOnReady: "/", status: { reviews, items } });
    const look = await screen.findByRole("list", { name: "Needs a look" });
    expect(rowDetails(look)).toContainEqual(expect.stringMatching(/^widgets#107 · @jordan · 2 findings · rebased, no code change( · .*)?$/));
    fireEvent.click(within(look).getByText("fix(store): make writers honor version constraints"));
    const note = (await screen.findByText("Rebased, no code change")).closest("[role=note]");
    expect(note).toHaveTextContent("this review of f1abd4c still applies at c83d20e, where Submit posts it.");
    expect(screen.queryByText("New commits since this review")).not.toBeInTheDocument();
  }, 30_000);

  it("says on a carried review which hunks the base changed code beside", async () => {
    const status = fixtures.status();
    const run = "20310727T011502Z-107";
    const rebased = { head_sha: "c83d20e7f6a1", reviewed_head: "f1abd4c90b2e", merge_base: "9e0d1c2b3a4f", at: "2031-07-26T19:00:00-07:00", by: "sync" as const,
      beside: [{ path: "store/writer.go", line: 42 }] };
    const reviews = status.reviews.map((review) => (review.run_id === run ? { ...review, new_commits: 3, rebased } : review));
    renderWithFakeHost({ openOnReady: `/reviews/${run}`, status: { reviews } });
    const note = (await screen.findByText(/^Rebased; the base changed code beside 1 hunk/)).closest("[role=note]");
    expect(note).toHaveTextContent("(store/writer.go:42), where no finding or comment is");
    expect(note).toHaveTextContent("this review of f1abd4c still applies at c83d20e, where Submit posts it.");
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

  it("says on a review that it wrote its repo's environment file, and where", async () => {
    const run = "20310727T011502Z-107";
    const note = "Generated an environment for sample-org/widgets: check it, /home/user/.config/whooper/sample-org-widgets-environment.json.";
    renderWithFakeHost({
      openOnReady: `/reviews/${run}`,
      shown: { [run]: { run: { repo: "sample-org/widgets", pr: 107, environment_generated: { note, path: "/home/user/.config/whooper/sample-org-widgets-environment.json" } } } },
    });
    expect((await screen.findByText(note)).closest("[role=note]")).toBeInTheDocument();
  });

  it("says Not synced yet before the first sync", async () => {
    renderWithFakeHost({ openOnReady: "/", status: { sync: { last: null, to_ask: 0 } } });
    await screen.findByRole("list", { name: "Ready to approve" });
    expect(syncLine()).toHaveTextContent("Not synced yet");
  });

  it("says nothing of the last sync for an older Whooper, whose status has no sync", async () => {
    renderWithFakeHost({ openOnReady: "/", status: { sync: undefined } });
    await screen.findByRole("list", { name: "Ready to approve" });
    expect(syncLine()).toBeNull();
    expect(screen.getByRole("button", { name: "Check now" })).toBeInTheDocument();
  });

  it("edits the sync settings in the Settings tab", async () => {
    const host = renderWithFakeHost({ openOnReady: "/settings" });
    const form = await screen.findByRole("form", { name: "Whooper settings" });
    const group = await within(form).findByRole("group", { name: "Sync with GitHub" });
    const every = await waitFor(() => {
      const field = within(group).getByLabelText(/^Sync every/);
      expect(field).toHaveValue(15);
      return field;
    });
    dom.input(every, { target: { value: "30" } });
    flush();
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(host.calls("save-settings")).toEqual([[JSON.stringify({ sync: { interval_minutes: 30 } })]]));
  });

  it("words how long ago the last sync ran", () => {
    const now = new Date("2031-07-27T15:00:00-07:00");
    expect(ago("2031-07-27T14:59:30-07:00", now)).toBe("just now");
    expect(ago("2031-07-27T14:57:00-07:00", now)).toBe("3 min ago");
    expect(ago("2031-07-27T12:30:00-07:00", now)).toBe("2 h ago");
    expect(ago("2031-07-25T12:30:00-07:00", now)).toBe("on Jul 25");
  });
});
