import { screen, waitFor, within } from "@testing-library/dom";
import { describe, expect, it } from "vitest";
import { NAME_RUN, reviewRecords, status } from "./fixtures";
import type { LocalWork, StatusWithReviews } from "./protocol";
import { renderWithFakeHost } from "./test/connect";
import { usePageCss } from "./test/layout";
import { SLOW } from "./test/review";

// Where a review ran: one that ran on a provider shows a cloud and the provider's name at the start of
// its row's details line, "CoreWeave", and of its header's, "Ran on CoreWeave", for a PR's review and
// local work alike; one that ran on this Mac shows neither.

const RUN = "20310727T010246Z-101";
const TITLE = "refactor(cache): separate the cache configuration";
const LOCAL: LocalWork = { path: "/Users/sam/widgets", branch: "search-v2", snapshot: true };

/** The fixture's status with RUN's review run on CoreWeave. */
function onCoreWeave(): Partial<StatusWithReviews> {
  return { reviews: status().reviews.map((r) => (r.run_id === RUN ? { ...r, provider: "coreweave" } : r)) };
}

/** The fixture's status with NAME_RUN's review as local work that ran on CoreWeave. */
function localOnCoreWeave(): Partial<StatusWithReviews> {
  const all = status();
  return {
    reviews: all.reviews.map((r) =>
      r.run_id === NAME_RUN ? { ...r, pr: null, url: null, title: "search-v2 · local work", needs_you: false, local: LOCAL, provider: "coreweave" } : r,
    ),
    items: all.items.map((i) =>
      i.id === NAME_RUN ? { ...i, group: "local", title: "search-v2 · local work", detail: "widgets · uncommitted changes · needs a look · 2 comments", actions: ["remove"] } : i,
    ),
  };
}

/** The details line of the row of run in the list. */
const rowLine = (run: string) => document.querySelector<HTMLElement>(`[data-row="${run}"] .w-row-detail`);
/** The details line under the review's title, once the header reads the review as whooper-status
 * lists it, which gives it Remove; before, a header of its own shows what whooper-show printed. */
async function headerLine(title: string) {
  await screen.findAllByRole("button", { name: "Remove" }, SLOW);
  return screen.getByRole("heading", { level: 1, name: title }).nextElementSibling!;
}

describe("where a review ran", () => {
  it("starts the row's details line of a review that ran on a provider with a cloud and the provider's name, and no other row's", async () => {
    renderWithFakeHost({ openOnReady: "/", status: onCoreWeave() });
    await screen.findByRole("list", { name: "Ready to approve" }, SLOW);
    const line = rowLine(RUN)!;
    expect(line).toHaveTextContent(/^CoreWeave · widgets#101 · @alex/);
    // The mark is the line's first part, so it is the last to drop out; the word carries its meaning.
    const mark = line.firstElementChild!.querySelector(".w-mark")!;
    expect(mark).toHaveTextContent(/^CoreWeave$/);
    expect(mark.querySelector("svg")).toHaveAttribute("aria-hidden", "true");
    const others = [...document.querySelectorAll<HTMLElement>("[data-row] .w-row-detail")].filter((other) => other !== line);
    expect(others.length).toBeGreaterThan(0);
    for (const other of others) expect(other.querySelector(".w-mark")).toBeNull();
  }, 30_000);

  it("keeps the details line to one line of parts that drop out whole, and the mark's cloud with its word", async () => {
    const removeCss = usePageCss();
    try {
      renderWithFakeHost({ openOnReady: "/", status: onCoreWeave() });
      await screen.findByRole("list", { name: "Ready to approve" }, SLOW);
      const line = rowLine(RUN)!;
      // jsdom lays nothing out, so this checks the rules: a wrapping flex line clipped to one line,
      // whose parts never wrap inside themselves.
      expect(getComputedStyle(line).display).toBe("flex");
      expect(getComputedStyle(line).overflow).toBe("hidden");
      for (const part of line.children) expect(getComputedStyle(part).whiteSpace).toBe("nowrap");
    } finally {
      removeCss();
    }
  }, 30_000);

  it("heads a review that ran on a provider with Ran on and the provider's name, on the details line under its title", async () => {
    renderWithFakeHost({ openOnReady: `/reviews/${RUN}`, status: onCoreWeave() });
    const line = await headerLine(TITLE);
    expect(line).toHaveTextContent(/^Ran on CoreWeave · widgets#101 · @alex/);
    expect(line.querySelector(".w-mark svg")).toHaveAttribute("aria-hidden", "true");
  }, 30_000);

  it("heads a review that ran on this Mac with no mark", async () => {
    renderWithFakeHost({ openOnReady: `/reviews/${RUN}` });
    const line = await headerLine(TITLE);
    expect(line).toHaveTextContent(/^widgets#101 · @alex/);
    expect(line.querySelector(".w-mark")).toBeNull();
  }, 30_000);

  it("marks local work that ran on a provider in its row, as a PR's review", async () => {
    renderWithFakeHost({ openOnReady: "/", status: localOnCoreWeave() });
    await waitFor(() => expect(document.querySelector('[data-section="local"]')).toBeTruthy(), SLOW);
    expect(rowLine(NAME_RUN)).toHaveTextContent(/^CoreWeave · widgets · uncommitted changes · needs a look · 2 comments/);
  }, 30_000);

  it("marks a review a cause holds back that ran on a provider, as its row, with or without a title", async () => {
    const docker = status().reviews.find((r) => r.cause?.id === "docker_unavailable")!.cause;
    renderWithFakeHost({
      openOnReady: "/causes/docker_unavailable",
      status: {
        reviews: status().reviews.map((r) =>
          r.run_id === "20310727T013000Z-115" || r.run_id === "20310727T011502Z-107" ? { ...r, outcome: "waiting" as const, cause: docker, provider: "coreweave" } : r,
        ),
      },
    });
    const list = await screen.findByRole("list", { name: "Reviews it holds back" }, SLOW);
    const held = within(list).getAllByRole("button");
    // One with no title has its PR for a title, and the mark alone under it.
    expect(held.map((b) => b.textContent)).toEqual(["widgets#115CoreWeave", "fix(store): make writers honor version constraintsCoreWeave · widgets#107"]);
    for (const b of held) expect(b.querySelector(".w-details .w-mark svg")).toHaveAttribute("aria-hidden", "true");
  }, 30_000);

  it("heads local work that ran on a provider with Ran on and the provider's name", async () => {
    const run = reviewRecords().find((r) => r.run_id === NAME_RUN)!;
    renderWithFakeHost({
      openOnReady: `/reviews/${NAME_RUN}`,
      status: localOnCoreWeave(),
      shown: { [NAME_RUN]: { title: null, run: { repo: run.repo, pr: 0, head_sha: run.head_sha ?? undefined, local: LOCAL } } },
    });
    const line = await headerLine("search-v2 · local work");
    // The checkout's path comes last, the home folder as ~.
    expect(line).toHaveTextContent(/^Ran on CoreWeave · widgets · uncommitted changes · (.* · )?~\/widgets$/);
  }, 30_000);
});
