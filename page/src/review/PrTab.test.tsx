import { screen, waitFor, within } from "@testing-library/dom";
import { afterEach, describe, expect, it } from "vitest";
import { NAME_RUN, RETRY_DESCRIPTION, RETRY_RUN } from "../fixtures";
import { setPanelTab } from "./Ask";
import { fireEvent, openReview, press, SLOW, walkthrough } from "../test/review";

const TITLE = "feat(upload): retry uploads with a policy";
const rail = () => screen.findByRole("button", { name: "Ask · PR · A" }, SLOW);
const prPanel = () => screen.getByRole("complementary", { name: "PR details" });
const tab = (name: string) => screen.getByRole("tab", { name });

/** Opens the retry review's Ask panel on its PR tab. */
async function openPrTab(runId = RETRY_RUN, options = {}) {
  const host = openReview(runId, {}, options);
  fireEvent.click(await rail());
  fireEvent.click(tab("PR"));
  return host;
}

afterEach(() => {
  setPanelTab("ask");
});

describe("the review's title", () => {
  it("heads the review's header in the walkthrough and the Diff, above the part of the page that scrolls", async () => {
    openReview(RETRY_RUN);
    await walkthrough();
    const heading = await screen.findByRole("heading", { level: 1, name: TITLE }, SLOW);
    const header = heading.closest(".w-review-header")!;
    expect(header).toBeTruthy();
    // The header sits beside the page's body, which alone scrolls, so the title stays in view.
    expect(header.closest(".w-page-body")).toBeNull();
    expect(header.parentElement!.querySelector(":scope > .w-page-body")).toBeTruthy();
    expect(within(header as HTMLElement).getByRole("link", { name: "widgets#131" })).toHaveAttribute("href", "https://github.com/example-org/widgets/pull/131");
    // The details line under the title, as a row's, by the repo's short name.
    expect(heading.nextElementSibling).toHaveTextContent(/^widgets#131 · @sam · \+10 −1 · 2 files$/);
    // A narrow pane cuts the title to one line; its tooltip holds the whole of it.
    expect(heading).toHaveAttribute("title", TITLE);
    // Under it, the walkthrough's h2 heads its h3 sections, so no level is skipped.
    const walk = screen.getByRole("heading", { level: 2, name: "Walkthrough" });
    expect(walk.compareDocumentPosition(screen.getByRole("heading", { level: 3, name: /^About this PR/ })) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "Diff" }));
    await screen.findByRole("group", { name: "Diff layout" });
    // One heading names the PR, the same one, in the Diff too.
    expect(screen.getAllByRole("heading", { level: 1 })).toEqual([screen.getByRole("heading", { level: 1, name: TITLE })]);
    expect(screen.getByRole("heading", { level: 1 }).closest(".w-page-body")).toBeNull();
  });
});

describe("the Ask panel's PR tab", () => {
  it("is a tab beside Ask that the keys reach, and the panel opens on the tab chosen last", async () => {
    openReview(RETRY_RUN);
    fireEvent.click(await rail());
    expect(tab("Ask")).toHaveAttribute("aria-selected", "true");
    expect(tab("Ask")).toHaveAttribute("tabindex", "0");
    expect(tab("PR")).toHaveAttribute("tabindex", "-1");

    tab("Ask").focus();
    fireEvent.keyDown(tab("Ask"), { key: "ArrowRight" });
    expect(tab("PR")).toHaveAttribute("aria-selected", "true");
    expect(tab("PR")).toHaveFocus();
    expect(within(prPanel()).getByRole("tabpanel")).toHaveAttribute("id", "ask-panel-pr");
    expect(within(prPanel()).getByRole("button", { name: "Refresh" })).toBeInTheDocument();

    // Folded and opened again, the panel shows the PR tab.
    fireEvent.click(within(prPanel()).getByRole("button", { name: "Fold the Ask panel" }));
    fireEvent.click(await rail());
    expect(tab("PR")).toHaveAttribute("aria-selected", "true");

    // A, as anywhere in the review, opens the Ask tab with its question box.
    press("a");
    expect(tab("Ask")).toHaveAttribute("aria-selected", "true");
    expect(screen.getByRole("complementary", { name: "Ask about this PR" })).toBeInTheDocument();
    fireEvent.keyDown(tab("Ask"), { key: "End" });
    expect(tab("PR")).toHaveAttribute("aria-selected", "true");
    fireEvent.keyDown(tab("PR"), { key: "Home" });
    expect(tab("Ask")).toHaveAttribute("aria-selected", "true");
  });

  it("keeps the tab chosen last for the next review the page opens", async () => {
    const host = await openPrTab();
    host.open(`/reviews/${NAME_RUN}`);
    fireEvent.click(await rail());
    expect(tab("PR")).toHaveAttribute("aria-selected", "true");
  });

  it("shows the description as Markdown, and Show raw shows the exact text", async () => {
    await openPrTab();
    const description = within(prPanel()).getByRole("region", { name: "Description" });
    expect(within(description).getByRole("heading", { name: "Why" })).toBeInTheDocument();
    expect(within(description).getByText("3").tagName).toBe("STRONG");
    const toggle = within(description).getByRole("button", { name: "Show raw" });
    expect(toggle).toHaveAttribute("aria-pressed", "false");

    fireEvent.click(toggle);
    expect(toggle).toHaveAttribute("aria-pressed", "true");
    expect(within(description).getByLabelText("Description as written").textContent).toBe(RETRY_DESCRIPTION);
    expect(within(description).queryByRole("heading", { name: "Why" })).toBeNull();

    fireEvent.click(toggle);
    expect(within(description).getByRole("heading", { name: "Why" })).toBeInTheDocument();
  });

  it("lists the branches, labels, reviewers, and each check, failed first with how it failed", async () => {
    const host = await openPrTab();
    const panel = prPanel();
    expect(panel).toHaveTextContent("Branchessam/upload-retry into main");
    expect(panel).toHaveTextContent("Labelsbackendneeds-qa");
    expect(panel).toHaveTextContent("Reviewersana approved · lee changes requested · example-org/storage requested");

    const checks = within(panel).getByRole("region", { name: "Checks" });
    expect(checks).toHaveTextContent("On cccc222, the PR's head now; the review read 2252c0f.");
    expect(checks).toHaveTextContent("1 failed · 1 pending · 2 passed · 1 skipped");
    const rows = within(checks)
      .getAllByRole("listitem")
      .map((row) => [row.dataset.state, row.querySelector(".pr-check-name")!.textContent]);
    expect(rows).toEqual([
      ["failed", "CI / test"],
      ["pending", "CI / lint"],
      ["passed", "CI / build"],
      ["passed", "ci/coverage"],
      ["skipped", "Preview / deploy-preview"],
    ]);
    const failed = within(checks).getAllByRole("listitem")[0];
    expect(failed).toHaveTextContent("failed");
    expect(failed.querySelector(".pr-check-summary")!.textContent).toBe(
      "1 test failed\nretry::tests::delay_is_capped: assertion failed: delay(64) < Duration::from_secs(600)",
    );
    expect(within(checks).getAllByRole("listitem")[1].querySelector(".pr-check-summary")).toBeNull();

    // A GitHub link opens through the host; another site's, which Prompting Time won't open, shows as text.
    fireEvent.click(within(failed).getByRole("link", { name: "Open" }));
    await waitFor(() => expect(host.opened).toEqual(["https://github.com/example-org/widgets/actions/runs/2"]));
    const coverage = within(checks).getAllByRole("listitem")[3];
    expect(within(coverage).queryByRole("link")).toBeNull();
    expect(coverage).toHaveTextContent("https://coverage.example/widgets/131");
    expect(within(checks).getAllByRole("listitem")[4].querySelector("a")).toBeNull();
  });

  it("Refresh reads the PR again with wooper details and shows what it read, and says why when it fails", async () => {
    let refuse = false;
    const host = await openPrTab(RETRY_RUN, { refuse: (action: string) => (refuse && action === "details" ? "wooper-details: couldn't read example-org/widgets#131: HTTP 502" : null) });
    fireEvent.click(within(prPanel()).getByRole("button", { name: "Refresh" }));
    expect(within(prPanel()).getByRole("button", { name: "Refreshing…" })).toBeDisabled();
    expect(await within(prPanel()).findByText("Read the PR from GitHub.")).toBeInTheDocument();
    expect(host.calls("details")).toEqual([[RETRY_RUN]]);
    // The check that was pending has passed since.
    await waitFor(() => expect(within(prPanel()).getByRole("region", { name: "Checks" })).toHaveTextContent("1 failed · 3 passed · 1 skipped"));

    refuse = true;
    fireEvent.click(within(prPanel()).getByRole("button", { name: "Refresh" }));
    expect(await within(prPanel()).findByRole("alert")).toHaveTextContent("Failed: wooper-details: couldn't read example-org/widgets#131: HTTP 502");
    // What it read before stays.
    expect(within(prPanel()).getByRole("region", { name: "Checks" })).toHaveTextContent("1 failed · 3 passed · 1 skipped");
  });

  it("for a review Wooper read no details for, shows the description and says Refresh reads the rest", async () => {
    // The page's own read of them as the review opens fails, as when GitHub can't be reached.
    let refuse = true;
    const host = openReview(NAME_RUN, { pr_details: null }, { refuse: (action: string) => (refuse && action === "details" ? "wooper-details: couldn't read: HTTP 502" : null) });
    fireEvent.click(await rail());
    fireEvent.click(tab("PR"));
    await waitFor(() => expect(host.calls("details")).toEqual([[NAME_RUN]]));
    await waitFor(() => expect(prPanel()).toHaveTextContent("Wooper hasn't read this PR's labels, reviewers, or checks yet."));
    refuse = false;
    const panel = prPanel();
    expect(within(panel).queryByRole("region", { name: "Checks" })).toBeNull();
    expect(within(panel).getByRole("region", { name: "Description" })).toHaveTextContent("Projects check their names before they get a bucket.");

    fireEvent.click(within(panel).getByRole("button", { name: "Refresh" }));
    const checks = await within(prPanel()).findByRole("region", { name: "Checks" });
    expect(checks).toHaveTextContent("No checks ran on this commit.");
    expect(prPanel()).toHaveTextContent("LabelsNone");
    expect(prPanel()).toHaveTextContent("ReviewersNone yet");
  });

  it("reads no PR details for a review of local work, which has no PR", async () => {
    const local = { path: "/home/user/widgets", branch: "search-v2", snapshot: true };
    const host = openReview(NAME_RUN, { pr_details: null, run: { repo: "example-org/widgets", local } });
    await walkthrough();
    await waitFor(() => expect(host.calls("show-review").length).toBeGreaterThan(0));
    await new Promise((settle) => setTimeout(settle, 50));
    expect(host.calls("details")).toEqual([]);
  });

  it("reads the PR's details once on its own when Wooper never read them, saying Loading images… meanwhile", async () => {
    let release: () => void = () => {};
    const held = new Promise<void>((go) => (release = go));
    const description = "Projects check their names.\n\n![The new error](https://github.com/user-attachments/assets/1)";
    const host = openReview(NAME_RUN, { pr_details: null, description }, { wait: (action) => (action === "details" ? held : undefined) });
    fireEvent.click(await rail());
    fireEvent.click(tab("PR"));
    await waitFor(() => expect(host.calls("details")).toEqual([[NAME_RUN]]));
    const panel = prPanel();
    expect(await within(panel).findByText("Loading images…")).toBeInTheDocument();
    expect(panel).toHaveTextContent("Reading this PR's labels, reviewers, and checks from GitHub…");

    release();
    expect(await within(prPanel()).findByRole("region", { name: "Checks" })).toHaveTextContent("No checks ran on this commit.");
    expect(within(prPanel()).queryByText("Loading images…")).toBeNull();
    // Read again, as after a file changed, or opened again, the review reads no details on its own.
    host.changed(null);
    host.open("/reviews");
    host.open(`/reviews/${NAME_RUN}`);
    expect(await screen.findByRole("region", { name: "Checks" }, SLOW)).toBeInTheDocument();
    expect(host.calls("details")).toEqual([[NAME_RUN]]);
  });

  it("reads no details on its own for a review that has them", async () => {
    const host = await openPrTab();
    expect(within(prPanel()).getByRole("region", { name: "Checks" })).toBeInTheDocument();
    host.changed(null);
    await new Promise((wake) => setTimeout(wake, 300));
    expect(host.calls("details")).toEqual([]);
  });

  it("says a PR has no description", async () => {
    openReview(RETRY_RUN, { description: null });
    fireEvent.click(await rail());
    fireEvent.click(tab("PR"));
    const description = within(prPanel()).getByRole("region", { name: "Description" });
    expect(description).toHaveTextContent("The PR has no description.");
    expect(within(description).queryByRole("button", { name: "Show raw" })).toBeNull();
  });
});
