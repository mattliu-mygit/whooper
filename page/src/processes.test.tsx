import { fireEvent as dom, screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { describe, expect, it, vi } from "vitest";
import * as fixtures from "./fixtures";
import type { RunningItem, StuckItem } from "./protocol";
import { renderWithFakeHost } from "./test/connect";
import { queryStatus } from "./test/status";

const fireEvent = { click: (element: Element) => (dom.click(element), flush()) };
const nav = () => screen.getByRole("navigation", { name: "Whooper" });
const tab = (name: string) => within(nav()).getByRole("button", { name: new RegExp(`^${name}`) });
/** The titles of a list's rows, by the list's name, once it shows. */
const rowTitles = async (name: string) => [...(await screen.findByRole("list", { name })).querySelectorAll(".w-row-title")].map((t) => t.textContent);

/** Each row's buttons, by the row's ID. */
const buttonsByRow = (list: HTMLElement) =>
  Object.fromEntries([...list.querySelectorAll<HTMLElement>("[data-row]")].map((row) => [row.dataset.row, within(row).queryAllByRole("button").map((b) => b.textContent)]));

const unposted: StuckItem = {
  id: "unposted:20310727T010246Z-12",
  kind: "unposted",
  title: "widgets#12 · fixes pushed, review not posted",
  detail: "GitHub: Can not approve your own pull request · pushed b2d718f",
  at: "2031-07-27T01:42:00-07:00",
  run_id: "20310727T010246Z-12",
  repo: "example-org/widgets",
  pr: 12,
  pr_open: true,
};

describe("the Processes tab", () => {
  it("shows what is stuck, what runs, and what was left, each section with its count", async () => {
    renderWithFakeHost({
      openOnReady: "/processes",
      processes: {
        stuck: [unposted],
        left_behind: [{ id: "lock:locks/example-org-widgets-12", kind: "lock", title: "locks/example-org-widgets-12", bytes: 4.3 * 1024 * 1024 }],
      },
    });
    expect(await screen.findByRole("heading", { name: "Processes" })).toBeInTheDocument();
    const headings = await waitFor(() => {
      const found = [...document.querySelectorAll(".w-section-title")].map((h) => h.textContent);
      expect(found).toHaveLength(3);
      return found;
    });
    expect(headings).toEqual(["Stuck · 1", "Running · 6", "Left behind · 1"]);

    // A review stuck at posting says GitHub's answer and the commit pushed.
    const card = screen.getByRole("region", { name: unposted.title });
    expect(card).toHaveTextContent("GitHub: Can not approve your own pull request · pushed b2d718f");
    expect(within(card).getAllByRole("button").map((b) => b.textContent)).toEqual(["Post review…", "I posted it"]);

    expect(await rowTitles("Running")).toEqual([
      "whooper run",
      "Round",
      "Review · widgets#120",
      "Fix agent · widgets#131",
      "Sandbox keeper · widgets#131 review sandbox",
      "Provider cleanup · widgets#107",
    ]);
    const running = screen.getByRole("list", { name: "Running" });
    const keeper = running.querySelector('[data-row="keeper:2a51fc48"]')!;
    // A helper says when it ends; a review on a provider says where it runs.
    expect(keeper).toHaveTextContent("CoreWeave");
    expect(keeper).toHaveTextContent("ends deletes in 8 min");
    expect(running.querySelector('[data-row="review:20310727T014000Z-120"]')).toHaveTextContent("Agent since 6:41 PM · pid 41030");
    // Work the user started has Stop…, the keeper Delete sandbox…, and what ends on its own nothing.
    expect(buttonsByRow(running)).toEqual({
      run: [],
      round: [],
      "review:20310727T014000Z-120": ["Stop…"],
      [`ask:${fixtures.RETRY_RUN}/2`]: ["Stop…"],
      "keeper:2a51fc48": ["Delete sandbox…"],
      "pid:51340": [],
    });

    expect(await rowTitles("Left behind")).toEqual(["locks/example-org-widgets-12"]);
    expect(screen.getByRole("list", { name: "Left behind" })).toHaveTextContent("PR lock of a review that no longer runs · 4 MB");
  });

  it("says so when nothing is stuck or left behind", async () => {
    renderWithFakeHost({ openOnReady: "/processes" });
    expect(await screen.findByText("Nothing is stuck.")).toBeInTheDocument();
    expect(screen.getByText("Nothing left behind. Each round clears what stopped reviews leave.")).toBeInTheDocument();
    expect(screen.queryByRole("list", { name: "Left behind" })).toBeNull();
  });

  it("is always in the sidebar, counting what is stuck, and /processes opens it", async () => {
    renderWithFakeHost({ openOnReady: "/processes", status: { stuck: 2 } });
    expect(await screen.findByRole("heading", { name: "Processes" })).toBeInTheDocument();
    await waitFor(() => expect(tab("Processes")).toHaveTextContent("Processes2"));
    expect(tab("Processes")).toHaveAttribute("aria-current", "page");
    expect([...nav().querySelectorAll(".w-nav-tab")].map((t) => t.firstChild?.textContent)).toEqual(["Reviews", "Past reviews", "Causes", "Processes", "Settings"]);
  });

  it("reads the list as it opens and again as files change while it shows, and not on another tab", async () => {
    const host = renderWithFakeHost({ openOnReady: "/" });
    expect(await screen.findByRole("heading", { name: "Reviews" })).toBeInTheDocument();
    expect(host.calls("processes")).toEqual([]);
    fireEvent.click(tab("Processes"));
    await waitFor(() => expect(host.calls("processes")).toHaveLength(1));
    host.filesChanged(["locks/example-org-widgets-12/pid"]);
    await waitFor(() => expect(host.calls("processes")).toHaveLength(2));
    fireEvent.click(tab("Reviews"));
    expect(await screen.findByRole("heading", { name: "Reviews" })).toBeInTheDocument();
    const before = host.calls("processes").length;
    host.filesChanged(["locks/example-org-widgets-12/pid"]);
    await waitFor(() => expect(host.calls("status").length).toBeGreaterThan(2));
    expect(host.calls("processes")).toHaveLength(before);
  });
});

describe("the Processes tab's buttons", () => {
  /** A run with a review in the fixtures, whose submit pushed the fixes and then had the review refused. */
  const RUN = "20310727T010246Z-101";
  const UNPOSTED = { fixes: { head: "beef0000" }, error: "gh: Unprocessable Entity (HTTP 422)" };
  const stuckReview: StuckItem = { ...unposted, id: `unposted:${RUN}`, run_id: RUN, title: "widgets#101 · fixes pushed, review not posted" };
  const FOLDER = "/checkouts/example-org-widgets/0";
  const pending: StuckItem = {
    id: `pending:${FOLDER}`,
    kind: "pending_teardown",
    title: "widgets#12 · teardown script didn't run",
    detail: `/config/teardown.sh · its review stopped and nothing ran it for ${FOLDER}`,
    at: "2031-07-27T09:00:00-07:00",
    run_id: "20310727T010246Z-12",
  };
  const stalled: StuckItem = {
    id: "stalled:20310727T020000Z-13",
    kind: "stalled",
    title: "widgets#13 · review stalled",
    detail: "Agent · no progress for 20 min",
    at: "2031-07-27T02:10:00-07:00",
    run_id: "20310727T020000Z-13",
  };
  const started = "2031-07-27T15:00:00-07:00";
  /** The fixture's processes, with an ask, a sync, a sandbox run, an ask host, and a teardown watcher. */
  const running: RunningItem[] = [
    ...fixtures.processes().running,
    { id: `ask:${fixtures.RETRY_RUN}/1`, kind: "ask", title: "Ask · widgets#131", detail: "Answers a question", pid: 51110, started_at: started },
    { id: "pid:61000", kind: "sync", title: "Sync", detail: "Reads 12 PRs", pid: 61000, started_at: started },
    { id: "pid:61010", kind: "sandbox_run", title: "Sandbox run · widgets#131", detail: "go test ./...", pid: 61010, started_at: started },
    { id: `host:${fixtures.RETRY_RUN}/3`, kind: "host", title: "Ask host · widgets#131", detail: "", pid: 61020, started_at: started, ends: "after 30 idle min" },
    { id: "pid:61030", kind: "teardown_watcher", title: "Teardown watcher · widgets#12", detail: "", pid: 61030, started_at: started, ends: "when its review ends" },
  ];
  const row = async (id: string) => {
    const list = await screen.findByRole("list", { name: "Running" });
    return await waitFor(() => list.querySelector<HTMLElement>(`[data-row="${CSS.escape(id)}"]`)!);
  };

  it.each([
    ["a review", "review:20310727T014000Z-120", "Stop this review?", "Stop review"],
    ["an ask", `ask:${fixtures.RETRY_RUN}/1`, "Stop this ask?", "Stop ask"],
    ["a fix agent", `ask:${fixtures.RETRY_RUN}/2`, "Stop this fix agent?", "Stop fix agent"],
    ["a sync", "pid:61000", "Stop this sync?", "Stop sync"],
    ["a sandbox run", "pid:61010", "Stop this sandbox run?", "Stop sandbox run"],
    ["a kept sandbox's keeper", "keeper:2a51fc48", "Delete this sandbox now?", "Delete sandbox"],
  ])("asks before it stops %s, sends nothing on Cancel, and stops it on confirm", async (_, id, question, confirm) => {
    const host = renderWithFakeHost({ openOnReady: "/processes", processes: { running } });
    const button = within(await row(id)).getByRole("button");
    fireEvent.click(button);
    let dialog = await screen.findByRole("alertdialog", { name: question });
    expect(dialog).toHaveTextContent(running.find((item) => item.id === id)!.title);
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
    expect(host.calls("processes-act")).toEqual([]);

    fireEvent.click(button);
    dialog = await screen.findByRole("alertdialog", { name: question });
    fireEvent.click(within(dialog).getByRole("button", { name: confirm }));
    await waitFor(() => expect(host.calls("processes-act")).toEqual([["--stop", id]]));
    // The tab reads the list again, which no longer has it.
    await waitFor(() => expect(screen.getByRole("list", { name: "Running" }).querySelector(`[data-row="${CSS.escape(id)}"]`)).toBeNull());
  });

  it("shows no button on the rows that end on their own or that Prompting Time starts and stops", async () => {
    renderWithFakeHost({ openOnReady: "/processes", processes: { running } });
    for (const id of ["run", "round", "pid:51340", `host:${fixtures.RETRY_RUN}/3`, "pid:61030"]) expect(within(await row(id)).queryByRole("button")).toBeNull();
    expect(await row("pid:61030")).toHaveTextContent("ends when its review ends");
  });

  it("says why on the row's line when Whooper refuses a stop, and keeps the row", async () => {
    const why = "whooper-processes: a review still uses the sandbox 2a51fc48";
    const host = renderWithFakeHost({ openOnReady: "/processes", refuse: (action) => (action === "processes-act" ? why : null) });
    const keeper = await row("keeper:2a51fc48");
    fireEvent.click(within(keeper).getByRole("button", { name: "Delete sandbox…" }));
    fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Delete sandbox" }));
    expect(await within(keeper).findByRole("alert")).toHaveTextContent(`Failed: ${why}`);
    expect(host.calls("processes-act")).toEqual([["--stop", "keeper:2a51fc48"]]);
    expect(await row("keeper:2a51fc48")).toBe(keeper);
    // Only that row says so.
    expect(screen.getAllByRole("alert")).toHaveLength(1);
  });

  it("asks before Clear all with each item and its size, sends nothing on Cancel, and clears them on confirm", async () => {
    const host = renderWithFakeHost({
      openOnReady: "/processes",
      processes: {
        left_behind: [
          { id: "lock:locks/example-org-widgets-12", kind: "lock", title: "locks/example-org-widgets-12", bytes: 4.3 * 1024 * 1024 },
          { id: "markers", kind: "marker", title: "1 fix-agent marker whose ask no longer runs" },
        ],
      },
    });
    await screen.findByRole("list", { name: "Left behind" });
    const section = screen.getByRole("region", { name: "Left behind · 2" });
    fireEvent.click(within(section).getByRole("button", { name: "Clear all" }));
    let dialog = await screen.findByRole("alertdialog", { name: "Clear 2 items left behind?" });
    expect([...within(dialog).getByRole("list", { name: "What Clear all removes" }).querySelectorAll("li")].map((li) => li.textContent)).toEqual([
      "locks/example-org-widgets-12 · 4 MB",
      "1 fix-agent marker whose ask no longer runs",
    ]);
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
    expect(host.calls("processes-act")).toEqual([]);

    fireEvent.click(within(section).getByRole("button", { name: "Clear all" }));
    dialog = await screen.findByRole("alertdialog", { name: "Clear 2 items left behind?" });
    fireEvent.click(within(dialog).getByRole("button", { name: "Clear all" }));
    await waitFor(() => expect(host.calls("processes-act")).toEqual([["--clear"]]));
    expect(await screen.findByText("Nothing left behind. Each round clears what stopped reviews leave.")).toBeInTheDocument();
    expect(await screen.findByText("removed 2 items left behind")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Clear all" })).toBeNull();
  });

  it("runs a pending teardown script with Run teardown now, without asking, and the card goes", async () => {
    const host = renderWithFakeHost({ openOnReady: "/processes", processes: { stuck: [pending] } });
    const card = await screen.findByRole("region", { name: pending.title });
    fireEvent.click(within(card).getByRole("button", { name: "Run teardown now" }));
    expect(screen.queryByRole("alertdialog")).toBeNull();
    await waitFor(() => expect(host.calls("cleanup")).toEqual([["--pending", FOLDER]]));
    expect(await screen.findByText("Nothing is stuck.")).toBeInTheDocument();
  });

  it("asks before it stops a stalled review, sends nothing on Cancel, and stops its review on confirm", async () => {
    const host = renderWithFakeHost({ openOnReady: "/processes", processes: { stuck: [stalled] } });
    const card = await screen.findByRole("region", { name: stalled.title });
    fireEvent.click(within(card).getByRole("button", { name: "Stop…" }));
    let dialog = await screen.findByRole("alertdialog", { name: "Stop this review?" });
    expect(dialog).toHaveTextContent("It shows no progress.");
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
    expect(host.calls("processes-act")).toEqual([]);

    fireEvent.click(within(card).getByRole("button", { name: "Stop…" }));
    dialog = await screen.findByRole("alertdialog", { name: "Stop this review?" });
    fireEvent.click(within(dialog).getByRole("button", { name: "Stop review" }));
    await waitFor(() => expect(host.calls("processes-act")).toEqual([["--stop", `review:${stalled.run_id}`]]));
    expect(await screen.findByText("Nothing is stuck.")).toBeInTheDocument();
  });

  it("posts an unposted review with Post review… after Prompting Time's confirmation alone, and the card goes", async () => {
    const confirmSubmit = vi.fn().mockResolvedValue(true);
    const host = renderWithFakeHost({ openOnReady: "/processes", processes: { stuck: [stuckReview] }, shown: { [RUN]: { unposted: UNPOSTED } }, confirmSubmit });
    const card = await screen.findByRole("region", { name: stuckReview.title });
    fireEvent.click(within(card).getByRole("button", { name: "Post review…" }));
    expect(screen.queryByRole("alertdialog")).toBeNull();
    await waitFor(() => expect(confirmSubmit).toHaveBeenCalledOnce());
    expect(host.calls("post-review")).toEqual([[RUN]]);
    expect(await screen.findByText("Nothing is stuck.")).toBeInTheDocument();
  });

  it("says nothing and keeps the card when Prompting Time's confirmation of Post review… is cancelled", async () => {
    const confirmSubmit = vi.fn().mockResolvedValue(false);
    const host = renderWithFakeHost({ openOnReady: "/processes", processes: { stuck: [stuckReview] }, shown: { [RUN]: { unposted: UNPOSTED } }, confirmSubmit });
    const card = await screen.findByRole("region", { name: stuckReview.title });
    fireEvent.click(within(card).getByRole("button", { name: "Post review…" }));
    await waitFor(() => expect(confirmSubmit).toHaveBeenCalledOnce());
    await waitFor(() => expect(within(card).getByRole("button", { name: "Post review…" })).toBeEnabled());
    expect(queryStatus(card)).toBeNull();
    expect(within(card).queryByRole("alert")).toBeNull();
    expect(host.calls("post-review")).toEqual([[RUN]]);
  });

  it("records I posted it without asking, and the card goes", async () => {
    const host = renderWithFakeHost({ openOnReady: "/processes", processes: { stuck: [stuckReview] }, shown: { [RUN]: { unposted: UNPOSTED } } });
    const card = await screen.findByRole("region", { name: stuckReview.title });
    fireEvent.click(within(card).getByRole("button", { name: "I posted it" }));
    expect(screen.queryByRole("alertdialog")).toBeNull();
    await waitFor(() => expect(host.calls("mark-posted")).toEqual([[RUN]]));
    expect(await screen.findByText("Nothing is stuck.")).toBeInTheDocument();
  });

  it("says why on the card's line when Whooper refuses I posted it, and keeps the card", async () => {
    const why = "whooper-submit: --posted-by-hand acts on a submit that did not finish";
    renderWithFakeHost({
      openOnReady: "/processes",
      processes: { stuck: [stuckReview] },
      shown: { [RUN]: { unposted: UNPOSTED } },
      refuse: (action) => (action === "mark-posted" ? why : null),
    });
    const card = await screen.findByRole("region", { name: stuckReview.title });
    fireEvent.click(within(card).getByRole("button", { name: "I posted it" }));
    expect(await within(card).findByRole("alert")).toHaveTextContent(`Failed: ${why}`);
    expect(screen.getByRole("region", { name: stuckReview.title })).toBe(card);
  });

  it("offers only I posted it for a review whose PR is closed", async () => {
    renderWithFakeHost({ openOnReady: "/processes", processes: { stuck: [{ ...stuckReview, pr_open: false }] } });
    const card = await screen.findByRole("region", { name: stuckReview.title });
    expect(within(card).getAllByRole("button").map((b) => b.textContent)).toEqual(["I posted it"]);
  });
});
