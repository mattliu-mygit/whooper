import { screen, waitFor, within } from "@testing-library/dom";
import { afterEach, describe, expect, it, vi } from "vitest";
import { RETRY_RUN } from "../fixtures";
import type { SinceImpact } from "../protocol";
import { HEAD_CHECK_MS } from "../store";
import { fireEvent, openReview, SLOW, walkthrough } from "../test/review";
import { getStatus } from "../test/status";

const RUN = RETRY_RUN;

/** What wooper show says the commits since the retry review change: of its places p1 and p2, its
 * layers l1 and l2, and its one draft comment, finding 1 on src/retry.rs line 7, those `changed` names. */
function impact(changed: { places?: string[]; layers?: string[]; drafts?: string[] } = {}, base: SinceImpact["base"] = "same_base"): SinceImpact {
  return {
    reviewed_head: "2252c0f0a1b2",
    head: "c".repeat(40),
    base,
    at: "2031-07-27T17:05:00-07:00",
    files: 2,
    places: { ids: ["p1", "p2"], changed: changed.places ?? [] },
    layers: { ids: ["l1", "l2"], changed: changed.layers ?? [] },
    drafts: { ids: ["1"], changed: changed.drafts ?? [] },
    resolved: null,
  };
}

const notice = () => screen.findByRole("region", { name: "Changes since you last looked" }, SLOW);
const impactLine = async () => {
  const line = (await notice()).querySelector<HTMLElement>(".w-since-impact");
  if (!line) throw new Error("no line on what the new commits change");
  return line;
};

afterEach(() => vi.restoreAllMocks());

describe("what the new commits change of a review", () => {
  it("counts the places, draft comments, and layers they change, and each count jumps to what it counts", async () => {
    openReview(RUN, { since_impact: impact({ places: ["p2"], layers: ["l2"], drafts: ["1"] }) });
    await walkthrough();
    const line = await waitFor(impactLine, SLOW);
    expect(line).toHaveTextContent(/^The new commits change 1 of 2 places, the lines of 1 of 1 included comment, and files in 1 of 2 layers\.Rerun review$/);
    expect(line.dataset.sinceImpact).toBe("changed");

    // The place it changes says so in Places to look, and a click on the count selects it.
    const tabs = screen.getAllByRole("tab");
    expect(tabs[1]).toHaveTextContent("changed since review");
    expect(tabs[0]).not.toHaveTextContent("changed since review");
    fireEvent.click(within(line).getByRole("button", { name: "1 of 2 places" }));
    await waitFor(() => expect(screen.getAllByRole("tab")[1]).toHaveAttribute("aria-selected", "true"));
    expect(document.querySelector(".place-title")).toHaveTextContent("changed since review");

    // The draft comment's count selects the place it sits at, whose card says so too.
    fireEvent.click(within(line).getByRole("button", { name: "1 of 1 included comment" }));
    await waitFor(() => expect(screen.getAllByRole("tab")[0]).toHaveAttribute("aria-selected", "true"));
    const card = await waitFor(() => document.querySelector<HTMLElement>('#place-panel-20310727T020000Z-131 [data-draft-id="1"]')!, SLOW);
    expect(card).toHaveTextContent("changed since review");
  }, 30_000);

  it("says the review likely still applies when none of its places or drafts' lines changed", async () => {
    openReview(RUN, { since_impact: impact({ layers: ["l1"] }) });
    await walkthrough();
    const line = await waitFor(impactLine, SLOW);
    expect(line).toHaveTextContent("None of your drafts' lines or places changed, only files in 1 of 2 layers · this review likely still applies.");
    expect(line.dataset.sinceImpact).toBe("none");
    expect(screen.getAllByRole("tab").some((tab) => tab.textContent?.includes("changed since review"))).toBe(false);
  }, 30_000);

  it("says the counts may hold the base branch's changes when the reviewed change does not replay onto the new base", async () => {
    openReview(RUN, { since_impact: impact({ places: ["p1"] }, "base_changes") });
    await walkthrough();
    expect(await waitFor(impactLine, SLOW)).toHaveTextContent("The counts may include the base branch's changes");
  }, 30_000);

  it("names the files whose counts may hold the base's edits when the replay kept the reviewed side of a conflict", async () => {
    const since_impact = { ...impact({ places: ["p1"] }, "resolved"), resolved: { files: ["src/retry.rs"], old_base: "a".repeat(40), new_base: "b".repeat(40) } };
    openReview(RUN, { since_impact });
    await walkthrough();
    expect(await waitFor(impactLine, SLOW)).toHaveTextContent(
      "In src/retry.rs, the counts may include the base branch's changes, as the base edited the same lines as the reviewed change.",
    );
  }, 30_000);

  it("offers Rerun review beside the line, which reruns the review", async () => {
    const host = openReview(RUN, { since_impact: impact({ places: ["p1"] }) });
    await walkthrough();
    const line = await waitFor(impactLine, SLOW);
    const rerun = await waitFor(() => {
      const button = within(line).getByRole("button", { name: "Rerun review" });
      expect(button).toBeEnabled();
      return button;
    }, SLOW);
    fireEvent.click(rerun);
    await waitFor(() => expect(host.calls("rerun")).toEqual([[RUN]]));
    await waitFor(async () => expect(getStatus(await notice())).toHaveTextContent("Queued a rerun"), SLOW);
  }, 30_000);

  it("says nothing of what the commits change before Wooper worked it out", async () => {
    openReview(RUN);
    await walkthrough();
    await notice();
    expect(document.querySelector(".w-since-impact")).toBeNull();
  }, 30_000);

  it("shows the line in the header's banner of a review without a walkthrough", async () => {
    const host = openReview(RUN, { overview: null, since_impact: impact({ drafts: ["1"] }) });
    const note = await waitFor(() => {
      const found = screen.getByRole("note");
      expect(found).toHaveTextContent("New commits since this review");
      expect(found.querySelector(".w-since-impact")).not.toBeNull();
      return found;
    }, SLOW);
    expect(note).toHaveTextContent(/The new commits change the lines of 1 of 1 included comment\./);
    const rerun = await waitFor(() => {
      const button = within(note).getByRole("button", { name: "Rerun review" });
      expect(button).toBeEnabled();
      return button;
    }, SLOW);
    fireEvent.click(rerun);
    await waitFor(() => expect(host.calls("rerun")).toEqual([[RUN]]));
  }, 30_000);
});

describe("the page's check of a review's PR head", () => {
  it("checks the PR's head as the review opens and shows what the check found in place, checked just now", async () => {
    const host = openReview(RUN, {}, { checkHead: (id) => (id === RUN ? { since_impact: impact({ places: ["p1"] }) } : null) });
    await walkthrough();
    await waitFor(() => expect(host.calls("sync")).toEqual([["--run", RUN]]));
    const line = await waitFor(impactLine, SLOW);
    expect(line).toHaveTextContent("The new commits change 1 of 2 places.");
    expect(line).toHaveTextContent("· checked just now");
  }, 30_000);

  it("checks again on the page's focus only once a minute passed since the last check", async () => {
    const start = Date.now();
    const now = vi.spyOn(Date, "now").mockReturnValue(start);
    const host = openReview(RUN);
    await walkthrough();
    await waitFor(() => expect(host.calls("sync")).toHaveLength(1));
    window.dispatchEvent(new Event("focus"));
    now.mockReturnValue(start + HEAD_CHECK_MS - 1000);
    window.dispatchEvent(new Event("focus"));
    await new Promise((wake) => setTimeout(wake, 50));
    expect(host.calls("sync")).toHaveLength(1);
    now.mockReturnValue(start + HEAD_CHECK_MS + 1000);
    window.dispatchEvent(new Event("focus"));
    await waitFor(() => expect(host.calls("sync")).toEqual([["--run", RUN], ["--run", RUN]]));
  }, 30_000);

  it("shows nothing new when the check fails", async () => {
    const host = openReview(RUN, {}, { refuse: (action) => (action === "sync" ? "wooper-sync: couldn't read example-org/widgets#131: HTTP 502" : null) });
    await walkthrough();
    await waitFor(() => expect(host.calls("sync")).toHaveLength(1));
    await notice();
    expect(document.querySelector(".w-since-impact")).toBeNull();
    expect(screen.queryByText(/HTTP 502/)).not.toBeInTheDocument();
  }, 30_000);
});
