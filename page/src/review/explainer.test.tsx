import { screen, waitFor, within } from "@testing-library/dom";
import { describe, expect, it } from "vitest";
import { RETRY_RUN, retryOverview } from "../fixtures";
import type { Overview } from "../protocol";
import { fireEvent, follows, openReview, sectionFold, SLOW, walkthrough } from "../test/review";

const RUN = RETRY_RUN;
/** A promise the test settles, which a fake call waits for. */
function deferred() {
  let resolve!: () => void;
  const promise = new Promise<void>((r) => (resolve = r));
  return { promise, resolve };
}
const section = (part: string) => document.querySelector<HTMLElement>(`[data-part="${part}"]`)!;
const explainButton = () => within(section("explainer")).queryByRole("button", { name: "Explain this PR" });

function explained(): Overview {
  return {
    ...retryOverview(),
    explainer: {
      what: "Lets a client retry a failed upload, a send of one file, up to five times.",
      why: "A user on a slow network loses a 2 GB upload to one dropped connection.",
      how_it_fits: "PR 4 of 6 in the widgets stack.",
      glossary: [
        { term: "upload", definition: "One file the client sends to the server." },
        { term: "backoff", definition: "The wait between two tries, which grows each time." },
      ],
    },
  };
}

describe("What this PR does, which opens the walkthrough", () => {
  it("says what the PR does, why, and where it fits, lists its terms, and sits open between the verdict and the description", async () => {
    openReview(RUN, { overview: explained() });
    await walkthrough();
    const explainer = await waitFor(() => section("explainer"), SLOW);
    expect(sectionFold("explainer")).toHaveAttribute("aria-expanded", "true");
    expect(within(explainer).getByRole("heading", { name: "What this PR does" })).toBeInTheDocument();
    expect(follows(document.querySelector('[data-part="verdict"]')!, explainer)).toBe(true);
    expect(follows(explainer, section("description"))).toBe(true);
    expect(explainer).toHaveTextContent("Lets a client retry a failed upload, a send of one file, up to five times.");
    expect(explainer).toHaveTextContent("Why A user on a slow network loses a 2 GB upload to one dropped connection.");
    expect(explainer).toHaveTextContent("Where it fits PR 4 of 6 in the widgets stack.");
    const terms = explainer.querySelector<HTMLElement>("dl[aria-label=Terms]")!;
    expect([...terms.querySelectorAll("dt")].map((dt) => dt.textContent)).toEqual(["upload", "backoff"]);
    expect([...terms.querySelectorAll("dd")].map((dd) => dd.textContent)).toEqual(["One file the client sends to the server.", "The wait between two tries, which grows each time."]);
    // The section's own words mark no term: its list defines them just below.
    expect(explainer.querySelector(".walk-term")).toBeNull();
    expect(explainButton()).toBeNull();
  }, 30_000);

  it("marks a term where a paragraph elsewhere first uses it, and a click or Enter shows and hides its definition", async () => {
    openReview(RUN, { overview: explained() });
    await walkthrough();
    fireEvent.click(await waitFor(() => sectionFold("summary"), SLOW));
    const summary = section("summary");
    // "Uploads" is the term upload, plural and capitalized, used once in the summary.
    const marks = await waitFor(() => {
      const found = summary.querySelectorAll<HTMLElement>(".walk-term");
      expect(found.length).toBe(1);
      return found;
    });
    const term = marks[0];
    expect(term.textContent).toBe("Uploads");
    expect(term).toHaveAttribute("role", "button");
    expect(term).toHaveAttribute("aria-expanded", "false");
    expect(within(summary).queryByRole("note")).toBeNull();
    fireEvent.click(term);
    expect(term).toHaveAttribute("aria-expanded", "true");
    expect(within(summary).getByRole("note")).toHaveTextContent("upload: One file the client sends to the server.");
    fireEvent.click(term);
    expect(within(summary).queryByRole("note")).toBeNull();
    fireEvent.keyDown(term, { key: "Enter" });
    expect(within(summary).getByRole("note")).toBeInTheDocument();
    // A term no paragraph uses marks nothing; a paragraph's second use of a term is left plain.
    expect(document.body.textContent).not.toContain("backoff is");
    expect([...document.querySelectorAll(".walk-term")].map((mark) => mark.textContent)).not.toContain("backoff");
  }, 30_000);

  it("offers Explain this PR on a review without it, shows the agent's steps while it runs, and then the explainer in place", async () => {
    const done = deferred();
    const host = openReview(RUN, {}, { wait: (action) => (action === "explain" ? done.promise : undefined) });
    await walkthrough();
    const explainer = await waitFor(() => section("explainer"), SLOW);
    expect(explainer).toHaveTextContent("Whooper's review didn't explain this PR in plain words.");
    fireEvent.click(await waitFor(() => explainButton()!, SLOW));
    await waitFor(() => expect(host.calls("explain")).toEqual([[RUN]]));
    const busy = await within(explainer).findByText("Explaining this PR in plain words…");
    expect(busy.closest("[aria-busy]")).toBeInTheDocument();
    expect(explainButton()).toBeNull();
    host.stepExplain(RUN, ["Reading github.json", "Reading overview.json", "Running whooper ask-read pr 131", "Searching docs for upload"]);
    await waitFor(() =>
      expect(within(explainer).getByRole("list", { name: "What the agent did so far" }).textContent).toBe("Reading overview.jsonRunning whooper ask-read pr 131Searching docs for upload"),
    );
    done.resolve();
    await waitFor(() => expect(section("explainer")).toHaveTextContent("Lets a caller retry an upload, a send of one file, up to five times."));
    await within(section("explainer")).findByText("Wrote What this PR does, with 2 terms.");
    expect(explainButton()).toBeNull();
    expect(screen.queryByText("Whooper's review didn't explain this PR in plain words.")).toBeNull();
  }, 30_000);

  it("stops Explain this PR, which keeps the walkthrough as it was and offers it again", async () => {
    const done = deferred();
    const host = openReview(RUN, {}, { wait: (action, args) => (action === "explain" && !args.includes("--stop") ? done.promise : undefined) });
    await walkthrough();
    fireEvent.click(await waitFor(() => explainButton()!, SLOW));
    await within(section("explainer")).findByText("Explaining this PR in plain words…");
    fireEvent.click(await within(section("explainer")).findByRole("button", { name: "Stop" }));
    await waitFor(() => expect(host.calls("explain")).toEqual([[RUN], [RUN, "--stop"]]));
    await within(section("explainer")).findByText("Stopped. The walkthrough is as it was.");
    done.resolve();
    await waitFor(() => expect(explainButton()).toBeInTheDocument());
    expect(section("explainer")).toHaveTextContent("Whooper's review didn't explain this PR in plain words.");
  }, 30_000);

  it("says why the last explanation failed, and offers it again", async () => {
    openReview(RUN, { explain: { status: "failed", error: "the agent exited 1 without an answer" } });
    await walkthrough();
    await within(await waitFor(() => section("explainer"), SLOW)).findByText("Couldn't explain the PR: the agent exited 1 without an answer", undefined, SLOW);
    expect(explainButton()).toBeInTheDocument();
  }, 30_000);
});
