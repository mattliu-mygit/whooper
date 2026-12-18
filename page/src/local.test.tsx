import { fireEvent, screen, waitFor, within } from "@testing-library/dom";
import { describe, expect, it } from "vitest";
import { NAME_RUN, reviewRecords, status } from "./fixtures";
import type { LocalWork, WhooperStatus } from "./protocol";
import { renderWithFakeHost } from "./test/connect";
import { SLOW, walkthrough } from "./test/review";

// A review of local work (whooper review-local): fixtures' NAME_RUN review, as if it reviewed branch
// search-v2 in the user's checkout instead of a pull request.

const LOCAL: LocalWork = { path: "/Users/sam/widgets", branch: "search-v2", snapshot: true };

function localStatus(): Partial<WhooperStatus> {
  const all = status();
  return {
    reviews: all.reviews.map((r) => (r.run_id === NAME_RUN ? { ...r, pr: null, url: null, title: "search-v2 · local work", needs_you: false, local: LOCAL } : r)),
    items: all.items.map((i) =>
      i.id === NAME_RUN ? { ...i, group: "local", title: "search-v2 · local work", detail: "example-org/widgets · needs a look · 2 comments", actions: ["remove"] } : i,
    ),
  };
}

const record = () => reviewRecords().find((r) => r.run_id === NAME_RUN)!;

describe("a review of local work", () => {
  it("lists in Your local work, with Remove on its row as a PR review has", async () => {
    const host = renderWithFakeHost({ openOnReady: "/", status: localStatus() });
    await waitFor(() => expect(document.querySelector('[data-section="local"]')).toBeTruthy(), SLOW);
    const section = document.querySelector<HTMLElement>('[data-section="local"]')!;
    expect(section.querySelector(".w-section-title")?.textContent).toBe("Your local work · 1");
    expect(within(section).getByText("search-v2 · local work")).toBeInTheDocument();
    fireEvent.click(within(section).getByRole("button", { name: "Actions for search-v2 · local work" }));
    fireEvent.click(await screen.findByRole("menuitem", { name: "Remove from the list" }));
    await waitFor(() => expect(host.calls("remove")).toEqual([[NAME_RUN]]));
  }, 30_000);

  it("asks before removing all of Your local work without speaking of pull requests or Rerun", async () => {
    const base = localStatus();
    const first = base.reviews!.find((r) => r.run_id === NAME_RUN)!;
    const firstItem = base.items!.find((i) => i.id === NAME_RUN)!;
    const id = "20310726T120000Z-local";
    const LOCAL_B: LocalWork = { path: "/Users/sam/widgets-2", branch: "search-v3", snapshot: false };
    const two = {
      reviews: [...base.reviews!, { ...first, run_id: id, title: "search-v3 · local work", local: LOCAL_B }],
      items: [...base.items!, { ...firstItem, id, route: `/reviews/${id}`, title: "search-v3 · local work" }],
    };
    renderWithFakeHost({ openOnReady: "/", status: two });
    await waitFor(() => expect(document.querySelector('[data-section="local"]')).toBeTruthy(), SLOW);
    const section = document.querySelector<HTMLElement>('[data-section="local"]')!;
    fireEvent.click(within(section).getByRole("button", { name: "Remove all 2 from the list" }));
    const dialog = await screen.findByRole("alertdialog", { name: "Remove 2 reviews from the list?" });
    expect(dialog).toHaveTextContent("They move to Past reviews, where Restore puts them back. Their files stay.");
    expect(dialog).not.toHaveTextContent(/pull request|Rerun/);
  }, 30_000);

  it("shows in Past reviews once removed, named by its repo and checkout, with Restore", async () => {
    const status = localStatus();
    const removed = {
      reviews: status.reviews!.map((r) => (r.run_id === NAME_RUN ? { ...r, removed_by_user: true } : r)),
      items: status.items!.filter((i) => i.id !== NAME_RUN),
    };
    renderWithFakeHost({ openOnReady: "/past", status: removed });
    await waitFor(() => expect(document.querySelector('[data-section="removed"]')).toBeTruthy(), SLOW);
    const section = document.querySelector<HTMLElement>('[data-section="removed"]')!;
    const row = within(section).getByText("search-v2 · local work").closest("li")!;
    expect(row).toHaveTextContent("example-org/widgets · local work in /Users/sam/widgets");
    expect(row).not.toHaveTextContent("#null");
    fireEvent.click(within(section).getByRole("button", { name: "Actions for search-v2 · local work" }));
    expect(await screen.findByRole("menuitem", { name: "Restore to the list" })).toBeInTheDocument();
  }, 30_000);

  it("is headed by its branch and checkout and offers Remove but no decision, Submit, Park, or Rerun", async () => {
    const run = record();
    renderWithFakeHost({
      openOnReady: `/reviews/${NAME_RUN}`,
      status: localStatus(),
      // whooper show gives a local review no title: it has no PR on GitHub.
      shown: { [NAME_RUN]: { title: null, run: { repo: run.repo, pr: 0, head_sha: run.head_sha ?? undefined, local: LOCAL } } },
    });
    await walkthrough();
    expect(await screen.findByRole("heading", { name: "search-v2 · local work" }, SLOW)).toBeInTheDocument();
    expect(screen.getByText(/^Local work in \/Users\/sam\/widgets · example-org\/widgets · with uncommitted changes/)).toBeInTheDocument();
    expect(screen.queryByRole("link", { name: /example-org\/widgets#/ })).toBeNull();
    await waitFor(() => expect(screen.queryByRole("button", { name: /^Decide/ })).toBeNull());
    for (const name of ["Park", "Rerun review"]) expect(screen.queryByRole("button", { name })).toBeNull();
    expect(screen.getByRole("button", { name: "Remove" })).toBeEnabled();
    expect(screen.queryByRole("region", { name: "Submit review" })).toBeNull();
    // The Ask panel shows the agent's conversations, with no question box or Swarm, and no capture starts here.
    fireEvent.click(screen.getByRole("button", { name: /^Ask · / }));
    const panel = await screen.findByRole("complementary", { name: /^Ask about/ }, SLOW);
    expect(within(panel).queryByRole("textbox", { name: "Question" })).toBeNull();
    expect(within(panel).queryByRole("button", { name: "Swarm" })).toBeNull();
    expect(screen.queryByRole("button", { name: /Capture/ })).toBeNull();
  }, 30_000);
});
