import { screen, waitFor, within } from "@testing-library/dom";
import { describe, expect, it } from "vitest";
import { RETRY_RUN, retryOverview } from "../fixtures";
import { fireEvent, openReview, SLOW, walkthrough } from "../test/review";

const RUN = RETRY_RUN;
/** A promise the test settles, which a fake call waits for. */
function deferred() {
  let resolve!: () => void;
  const promise = new Promise<void>((r) => (resolve = r));
  return { promise, resolve };
}
const placesSection = () => document.querySelector<HTMLElement>('[data-part="places"]')!;
const placeTitles = () => within(placesSection()).getAllByRole("tab").map((tab) => tab.querySelector(".places-list-text span")?.textContent);
const rewriteButton = () => within(placesSection()).queryByRole("button", { name: "Rewrite in plain words" });

describe("Rewrite in plain words, above Places to look", () => {
  it("rewrites a review's old places, shows the agent's steps while it runs, and then the new places in place", async () => {
    const done = deferred();
    const host = openReview(RUN, {}, { wait: (action) => (action === "rewrite-places" ? done.promise : undefined) });
    await walkthrough();
    // The second place has only a reason, from before each place said what could go wrong.
    expect(placeTitles()).toEqual(["The delay doubles without a cap", "Five attempts, not three"]);
    fireEvent.click(await waitFor(() => rewriteButton()!, SLOW));
    await waitFor(() => expect(host.calls("rewrite-places")).toEqual([[RUN]]));
    const busy = await within(placesSection()).findByText("Rewriting in plain words…");
    // A status screen readers announce, never marked busy, which would hold its words back, and without Stop.
    expect(busy.closest("[role=status]")).not.toHaveAttribute("aria-busy");
    expect(busy.closest("[role=status]")).not.toContainElement(within(placesSection()).getByRole("button", { name: "Stop" }));
    expect(rewriteButton()).toBeNull();
    expect(within(placesSection()).getByRole("button", { name: "Stop" })).toBeInTheDocument();

    host.stepRewrite(RUN, ["Reading places.patch", "Reading findings.json", "Reading log.md", "Searching for delay in head"]);
    // The last three steps.
    await waitFor(() =>
      expect(within(placesSection()).getByRole("list", { name: "What the agent did so far" }).textContent).toBe("Reading findings.jsonReading log.mdSearching for delay in head"),
    );

    done.resolve();
    await waitFor(() => expect(placeTitles()).toEqual(["The delay doubles without a cap", "Five attempts, not three, in plain words"]));
    await within(placesSection()).findByText("Rewrote 2 places in plain words.");
    expect(rewriteButton()).toBeNull();
    // The selected place shows its new words.
    fireEvent.click(within(placesSection()).getAllByRole("tab")[1]);
    expect(placesSection()).toHaveTextContent("What could go wrong: What could go wrong at p2.");
  }, 30_000);

  it("stops a rewrite, which keeps the places as they were and offers the rewrite again", async () => {
    const done = deferred();
    const host = openReview(RUN, {}, { wait: (action, args) => (action === "rewrite-places" && !args.includes("--stop") ? done.promise : undefined) });
    await walkthrough();
    fireEvent.click(await waitFor(() => rewriteButton()!, SLOW));
    await within(placesSection()).findByText("Rewriting in plain words…");
    await waitFor(() => expect(host.calls("rewrite-places")).toEqual([[RUN]]));
    fireEvent.click(await within(placesSection()).findByRole("button", { name: "Stop" }));
    await waitFor(() => expect(host.calls("rewrite-places")).toEqual([[RUN], [RUN, "--stop"]]));
    await within(placesSection()).findByText("Rewrite stopped. The places are as they were.");
    expect(host.calls("rewrite-places")).toEqual([[RUN], [RUN, "--stop"]]);
    done.resolve();
    await waitFor(() => expect(rewriteButton()).toBeInTheDocument());
    expect(placeTitles()).toEqual(["The delay doubles without a cap", "Five attempts, not three"]);
    expect(within(placesSection()).getByText("Rewrite stopped. The places are as they were.")).toBeInTheDocument();
  }, 30_000);

  it("says why the last rewrite failed, and offers it again", async () => {
    openReview(RUN, { places_rewrite: { status: "failed", error: "the agent exited 1 without an answer" } });
    await walkthrough();
    await within(placesSection()).findByText("Couldn't rewrite the places: the agent exited 1 without an answer", undefined, SLOW);
    expect(rewriteButton()).toBeInTheDocument();
  }, 30_000);

  it("offers no rewrite when every place already says what could go wrong", async () => {
    const overview = retryOverview();
    overview.places = overview.places.filter((place) => place.does !== undefined);
    openReview(RUN, { overview });
    await walkthrough();
    await waitFor(() => expect(placeTitles()).toEqual(["The delay doubles without a cap"]), SLOW);
    expect(rewriteButton()).toBeNull();
    expect(placesSection().querySelector(".places-rewrite")).toBeNull();
  }, 30_000);
});
