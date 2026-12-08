import { screen, waitFor, within } from "@testing-library/dom";
import { describe, expect, it } from "vitest";
import { ownStack, RETRY_RUN, retryOverview, retryOverviewWithExtras, widgetsStack } from "../fixtures";
import type { Shown } from "../protocol";
import { fireEvent, follows, openReview, sectionFold, SLOW, walkthrough } from "../test/review";
import { shortTitle, stackEntries } from "./StackMap";

const withStack = (shown: Partial<Shown> = {}) => openReview(RETRY_RUN, { overview: retryOverviewWithExtras(), stack: widgetsStack(), ...shown }, { status: ownStack() });
const map = () => screen.getByRole("region", { name: "Stack" });
const boxes = () => [...map().querySelectorAll<HTMLElement>(".walk-stack-box")];
const box = (pr: number) => boxes().find((b) => b.textContent!.includes(`#${pr}`))!;

describe("the walkthrough's stack map", () => {
  it("sits under the description and the undo lines, and the navigator lists it there", async () => {
    withStack();
    await walkthrough();
    const regions = ["Verdict", "About this PR", "Description", "Undo · Can break", "Stack", "Places to look"].map((name) => screen.getByRole("region", { name }));
    regions.slice(1).forEach((region, i) => expect(follows(regions[i], region)).toBe(true));
    const nav = screen.getByRole("navigation", { name: "Walkthrough" });
    const names = within(nav).getAllByRole("button").map((b) => b.textContent);
    expect(names.slice(names.indexOf("Verdict"), names.indexOf("Verdict") + 6)).toEqual(["Verdict", "About this PR", "Description", "Undo · Can break", "Stack", "Places to look2"]);
    expect(sectionFold("stack")).toHaveTextContent(/^Stack PR 4 of 6$/);
  }, 30_000);

  it("draws earlier PRs plain, this PR with its words and no button, and later PRs dashed, in one column per area, with a legend in words", async () => {
    withStack();
    await walkthrough();
    expect(map().querySelector(".walk-stack-legend")).toHaveTextContent("Earlier PRsThis PRLater PRs");
    expect([...map().querySelectorAll(".walk-stack-area-name")].map((n) => n.textContent)).toEqual(["Storage", "API and client"]);
    expect(boxes().map((b) => `${b.dataset.kind} ${b.textContent}`)).toEqual([
      "earlier 1 · #101Separate cache settings",
      "earlier 2 · #107Writers honor versions",
      "later 5 · #133Check project names",
      "earlier 3 · #120Page the orders list",
      "this 4 · #131Retry uploads with a policyThis PR",
      "later 6 · #135 · draft · not reviewedShow each retry's wait",
    ]);
    expect(box(131).tagName).toBe("DIV");
    expect(box(131)).toHaveAttribute("aria-current", "true");
    expect(box(120).tagName).toBe("BUTTON");
    expect(box(120)).toHaveAttribute("title", "feat(api): page the orders list");
  }, 30_000);

  it("opens a PR's review when the lists have one, and the PR on GitHub when they don't", async () => {
    const host = withStack();
    await walkthrough();
    fireEvent.click(box(135));
    await waitFor(() => expect(host.opened).toEqual(["https://github.com/example-org/widgets/pull/135"]));
    fireEvent.click(box(120));
    await screen.findByText("example-org/widgets#120", {}, SLOW);
    expect(host.opened).toHaveLength(1);
  }, 30_000);

  it("calls no PR the user reviewed on GitHub not reviewed", async () => {
    const approved = { state: "approved" as const, commit: null, head_moved: false, new_commits: null };
    const prs = widgetsStack().prs.map((p) => ({ repo: "example-org/widgets", pr: p.pr, title: p.title, draft: p.draft, github: p.pr === 135 ? approved : null }));
    const stacks = { reviews: { "example-org/widgets#101": { prs, cut: false } }, past: {} };
    openReview(RETRY_RUN, { overview: retryOverviewWithExtras(), stack: widgetsStack() }, { status: ownStack(), stacks });
    await walkthrough();
    // The Stack chip shows once the lists are read, which say whether 135 was reviewed.
    await screen.findByRole("button", { name: "Stack · 4 of 5" }, SLOW);
    expect(box(135).textContent).toBe("6 · #135 · draftShow each retry's wait");
  }, 30_000);

  it("shows one chain, with GitHub's titles cut short where no label is, when a PR has no area", async () => {
    withStack({ overview: retryOverviewWithExtras(false) });
    await walkthrough();
    expect(map().querySelector(".walk-stack-areas")).toBeNull();
    expect(map().querySelector(".walk-stack-chain")).not.toBeNull();
    expect(boxes().map((b) => b.textContent)).toEqual([
      "1 · #101Separate cache settings",
      "2 · #107Writers honor versions",
      "3 · #120Page the orders list",
      "4 · #131Retry uploads with a policyThis PR",
      "5 · #133Check project names",
      "6 · #135 · draft · not reviewedShow each retry's wait in the upload pr…",
    ]);
  }, 30_000);

  it("shows the titles alone for a review from before labels, and says when the read stopped at 40 PRs", async () => {
    withStack({ overview: retryOverview(), stack: { ...widgetsStack(), cut: true } });
    await walkthrough();
    expect(box(101)).toHaveTextContent("1 · #101Separate the cache configuration");
    expect(map()).toHaveTextContent("Whooper read the first 40 PRs of the stack and stopped, so it may have more.");
  }, 30_000);

  it.each([
    ["no saved stack", null],
    ["a stack of one", { ...widgetsStack(), prs: widgetsStack().prs.slice(3, 4) }],
    ["a stack without this PR", { ...widgetsStack(), prs: widgetsStack().prs.slice(0, 3) }],
  ])("draws no stack map for %s", async (_, stack) => {
    withStack({ stack });
    await walkthrough();
    expect(screen.queryByRole("region", { name: "Stack" })).toBeNull();
    expect(within(screen.getByRole("navigation", { name: "Walkthrough" })).queryByRole("button", { name: "Stack" })).toBeNull();
  }, 30_000);
});

describe("stack boxes' words", () => {
  it("cut a title's prefix and keep at most 40 characters, starting with a capital", () => {
    expect(shortTitle("feat(api): page the orders list")).toBe("Page the orders list");
    expect(shortTitle("fix!: a b")).toBe("A b");
    expect(shortTitle("Keep only shared types in domain")).toBe("Keep only shared types in domain");
    expect(shortTitle("x".repeat(50))).toBe(`${"X"}${"x".repeat(38)}…`);
  });

  it("take an area only when every PR's label has one", () => {
    const labels = retryOverviewWithExtras().stack_labels!;
    expect(stackEntries(widgetsStack(), labels, 131).map((e) => e.area)).toEqual(["Storage", "Storage", "API and client", "API and client", "Storage", "API and client"]);
    expect(stackEntries(widgetsStack(), labels.slice(1), 131).every((e) => e.area === null)).toBe(true);
  });
});
