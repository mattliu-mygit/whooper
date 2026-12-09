import { screen, waitFor, within } from "@testing-library/dom";
import { describe, expect, it } from "vitest";
import { RETRY_RUN, retryExplainer, retryOverview, retryOverviewWithExtras } from "../fixtures";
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
  return { ...retryOverview(), explainer: retryExplainer() };
}

/** An overview with nothing About this PR can show: no explainer, summary, or before and after. */
function bare(): Overview {
  const { summary: _, before_after: __, ...rest } = retryOverview();
  return rest;
}

/** The small headings of About this PR's parts, in order. */
const partNames = () => [...section("explainer").querySelectorAll(".walk-about-part > h4")].map((h) => h.textContent);
const part = (name: string) => section("explainer").querySelector<HTMLElement>(`[data-about="${name}"]`)!;

describe("About this PR, which opens the walkthrough", () => {
  it("gives the point, why, what with before and now, how with its code, the design decisions, where it fits, and the terms, open between the verdict and the description", async () => {
    openReview(RUN, { overview: explained() });
    await walkthrough();
    const about = await waitFor(() => section("explainer"), SLOW);
    expect(sectionFold("explainer")).toHaveAttribute("aria-expanded", "true");
    expect(within(about).getByRole("heading", { name: "About this PR" })).toBeInTheDocument();
    expect(follows(document.querySelector('[data-part="verdict"]')!, about)).toBe(true);
    expect(follows(about, section("description"))).toBe(true);
    // No second summary section after the description.
    expect(document.querySelector('[data-part="summary"]')).toBeNull();
    expect(about.querySelector(".walk-about-point")).toHaveTextContent("Makes the upload client ride out a short server outage instead of losing the upload.");
    expect(partNames()).toEqual(["Why", "What it does", "How it works", "Design decisions", "Where it fits", "Terms"]);
    expect(part("why")).toHaveTextContent("Someone on a train uploads a 2 GB file");
    expect(part("what")).toHaveTextContent("A failed upload, one file sent to the server, now retries up to five times");
    expect(part("what")).toHaveTextContent("Before this PR, a server that answered 503 for 2 seconds lost the upload. Now the same outage only delays it");
    // The older review's rows still show under What it does.
    expect(within(part("what")).getByRole("table")).toHaveTextContent("A failed upload");
    expect(part("how")).toHaveTextContent("send in src/client.rs asks RetryPolicy");
    const code = within(part("how")).getByRole("list", { name: "Key code" });
    expect([...code.querySelectorAll("a")].map((a) => [a.textContent, a.getAttribute("title")])).toEqual([
      ["RetryPolicy", "src/retry.rs:1"],
      ["send", "src/client.rs:2"],
    ]);
    const decisions = [...part("decisions").querySelectorAll("li")];
    expect(decisions.map((li) => li.querySelector(".walk-decision-choice")!.textContent)).toEqual(["Doubles the wait after each try.", "Keeps the policy in the client."]);
    expect(decisions[0]).toHaveTextContent("Rather than A fixed one-second wait.");
    expect(decisions[0]).toHaveTextContent("Backs off fast from a server that is down, but the fifth wait is 16 seconds.");
    expect(decisions[0]).not.toHaveTextContent("Inferred");
    expect(within(decisions[0]).getByRole("link", { name: "Code" })).toHaveAttribute("title", "src/retry.rs:7");
    expect(decisions[1]).toHaveTextContent("Inferred from the code: the PR doesn't say why.");
    expect(within(decisions[1]).queryByRole("link")).toBeNull();
    expect(part("fits")).toHaveTextContent("PR 4 of 6 in the widgets stack");
    const terms = about.querySelector<HTMLElement>("dl[aria-label=Terms]")!;
    expect([...terms.querySelectorAll("dt")].map((dt) => dt.textContent)).toEqual(["upload", "retry policy", "503"]);
    // The section's own words mark no term: its list defines them just below.
    expect(about.querySelector(".walk-term")).toBeNull();
    expect(explainButton()).toBeNull();
    // Folded, its title says the point.
    fireEvent.click(sectionFold("explainer"));
    expect(sectionFold("explainer")).toHaveTextContent(/^About this PR Makes the upload client ride out/);
  }, 30_000);

  it("shows a link to code where a layer shows its line, and else opens the line on GitHub at the reviewed head", async () => {
    const overview = explained();
    overview.explainer!.code = [...overview.explainer!.code!, { name: "Config", path: "src/config.rs", line: 40 }];
    const host = openReview(RUN, { overview });
    await walkthrough();
    const code = await waitFor(() => within(part("how")).getByRole("list", { name: "Key code" }), SLOW);
    const [policy, , config] = [...code.querySelectorAll("a")];
    expect(policy.getAttribute("href")).toMatch(/^https:\/\/github\.com\/example-org\/widgets\/blob\/[0-9a-f]+\/src\/retry\.rs#L1$/);
    fireEvent.click(policy);
    await waitFor(() => expect(document.querySelector('.walk-file[data-path="src/retry.rs"][data-target]')).not.toBeNull());
    expect(host.opened).toEqual([]);
    fireEvent.click(config);
    await waitFor(() => expect(host.opened).toEqual([config.getAttribute("href")]));
    expect(host.opened[0]).toMatch(/\/src\/config\.rs#L40$/);
  }, 30_000);

  it("shows an older review's summary, before and now, code line, and explainer in place of the parts it lacks, and offers Explain this PR", async () => {
    // A review from before the explainer: its summary said what the PR is for.
    openReview(RUN, { overview: retryOverviewWithExtras() });
    await walkthrough();
    const about = await waitFor(() => section("explainer"), SLOW);
    expect(about.querySelector(".walk-about-point")).toHaveTextContent("Uploads retry with a RetryPolicy instead of a fixed loop.");
    expect(partNames()).toEqual(["What it does", "How it works"]);
    expect(part("what")).toHaveTextContent("Before this PR, an upload that failed tried twice more at once");
    expect(within(part("what")).getByRole("table")).toHaveTextContent("tries 5 times, waiting longer each time");
    expect(part("how")).toHaveTextContent("RetryPolicy in src/retry.rs says how long send in src/client.rs waits before each try.");
    expect(explainButton()).toBeInTheDocument();
  }, 30_000);

  it("shows a review whose explainer predates the point with its what first and its summary as How it works", async () => {
    const { point: _, how: __, code: ___, decisions: ____, before: _____, now: ______, ...old } = retryExplainer();
    openReview(RUN, { overview: { ...retryOverviewWithExtras(), explainer: old } });
    await walkthrough();
    const about = await waitFor(() => section("explainer"), SLOW);
    expect(about.querySelector(".walk-about-point")).toBeNull();
    expect(partNames()).toEqual(["Why", "What it does", "How it works", "Where it fits", "Terms"]);
    expect(part("what")).toHaveTextContent(/^What it doesA failed upload, one file sent to the server/);
    expect(part("what")).toHaveTextContent("Before this PR, an upload that failed tried twice more at once");
    expect(part("how")).toHaveTextContent("Uploads retry with a RetryPolicy instead of a fixed loop. RetryPolicy in src/retry.rs says how long");
    expect(explainButton()).toBeInTheDocument();
    fireEvent.click(sectionFold("explainer"));
    expect(sectionFold("explainer")).toHaveTextContent(/^About this PR A failed upload, one file/);
  }, 30_000);

  it("marks a term where a paragraph elsewhere first uses it, and a click or Enter shows and hides its definition", async () => {
    openReview(RUN, { overview: explained() });
    await walkthrough();
    // The first place's context, "The upload client asks `RetryPolicy` ...", first uses the term upload.
    const place = await waitFor(() => document.querySelector<HTMLElement>(".places-place")!, SLOW);
    const marks = await waitFor(() => {
      const found = place.querySelectorAll<HTMLElement>(".walk-term");
      expect(found.length).toBeGreaterThan(0);
      return found;
    });
    const term = marks[0];
    expect(term.textContent).toBe("upload");
    expect(term).toHaveAttribute("role", "button");
    expect(term).toHaveAttribute("aria-expanded", "false");
    expect(within(place).queryByRole("note")).toBeNull();
    fireEvent.click(term);
    expect(term).toHaveAttribute("aria-expanded", "true");
    expect(within(place).getByRole("note")).toHaveTextContent("upload: One file the client sends to the server, in one or more requests.");
    fireEvent.click(term);
    expect(within(place).queryByRole("note")).toBeNull();
    fireEvent.keyDown(term, { key: "Enter" });
    expect(within(place).getByRole("note")).toBeInTheDocument();
  }, 30_000);

  it("offers Explain this PR on a review with nothing to show, shows the agent's steps while it runs, and then the new section in place", async () => {
    const done = deferred();
    const host = openReview(RUN, { overview: bare() }, { wait: (action) => (action === "explain" ? done.promise : undefined) });
    await walkthrough();
    const explainer = await waitFor(() => section("explainer"), SLOW);
    expect(explainer).toHaveTextContent("Whooper's review didn't explain this PR in plain words.");
    fireEvent.click(await waitFor(() => explainButton()!, SLOW));
    await waitFor(() => expect(host.calls("explain")).toEqual([[RUN]]));
    const busy = await within(explainer).findByText("Explaining this PR in plain words…");
    // A status screen readers announce, never marked busy, which would hold its words back, and without Stop.
    expect(busy.closest("[role=status]")).not.toHaveAttribute("aria-busy");
    expect(busy.closest("[role=status]")).not.toContainElement(within(explainer).getByRole("button", { name: "Stop" }));
    expect(explainButton()).toBeNull();
    host.stepExplain(RUN, ["Reading github.json", "Reading overview.json", "Running whooper ask-read pr 131", "Searching docs for upload"]);
    await waitFor(() =>
      expect(within(explainer).getByRole("list", { name: "What the agent did so far" }).textContent).toBe("Reading overview.jsonRunning whooper ask-read pr 131Searching docs for upload"),
    );
    done.resolve();
    await waitFor(() => expect(section("explainer")).toHaveTextContent("Makes the upload client ride out a short server outage"));
    await within(section("explainer")).findByText("Wrote About this PR, with 2 design decisions and 3 terms.");
    expect(partNames()).toContain("Design decisions");
    expect(explainButton()).toBeNull();
    expect(screen.queryByText("Whooper's review didn't explain this PR in plain words.")).toBeNull();
  }, 30_000);

  it("stops Explain this PR, which keeps the walkthrough as it was and offers it again", async () => {
    const done = deferred();
    const host = openReview(RUN, { overview: bare() }, { wait: (action, args) => (action === "explain" && !args.includes("--stop") ? done.promise : undefined) });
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
