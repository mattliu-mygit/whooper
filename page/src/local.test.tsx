import { fireEvent, screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { describe, expect, it } from "vitest";
import { NAME_RUN, reviewRecords, status } from "./fixtures";
import type { LocalWork, StatusWithReviews } from "./protocol";
import { renderWithFakeHost } from "./test/connect";
import { SLOW, walkthrough } from "./test/review";

// A review of local work (wooper review-local-work): fixtures' NAME_RUN review, as if it reviewed branch
// search-v2 in the user's checkout instead of a pull request.

const LOCAL: LocalWork = { path: "/Users/sam/widgets", branch: "search-v2", snapshot: true };

function localStatus(): Partial<StatusWithReviews> {
  const all = status();
  return {
    reviews: all.reviews.map((r) => (r.run_id === NAME_RUN ? { ...r, pr: null, url: null, title: "search-v2 · local work", needs_you: false, local: LOCAL } : r)),
    items: all.items.map((i) =>
      i.id === NAME_RUN ? { ...i, group: "local", title: "search-v2 · local work", detail: "widgets · uncommitted changes · needs a look · 2 comments", actions: ["remove"] } : i,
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
    fireEvent.click(await screen.findByRole("menuitem", { name: "Remove" }));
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
    fireEvent.click(within(section).getByRole("button", { name: "Remove all 2" }));
    const dialog = await screen.findByRole("alertdialog", { name: "Remove 2 reviews from the list?" });
    expect(dialog).toHaveTextContent("They move to Past reviews, where Restore puts them back. Their files stay.");
    expect(dialog).not.toHaveTextContent(/pull request|Rerun/);
  }, 30_000);

  it("shows in Past reviews once removed, named by its repo, with Restore", async () => {
    const status = localStatus();
    const removed = {
      reviews: status.reviews!.map((r) => (r.run_id === NAME_RUN ? { ...r, removed_by_user: true } : r)),
      items: status.items!.filter((i) => i.id !== NAME_RUN),
    };
    renderWithFakeHost({ openOnReady: "/past", status: removed });
    await waitFor(() => expect(document.querySelector('[data-section="removed"]')).toBeTruthy(), SLOW);
    const section = document.querySelector<HTMLElement>('[data-section="removed"]')!;
    const row = within(section).getByText("search-v2 · local work").closest("li")!;
    // The row's title names the branch; its details line says less, with no checkout path.
    expect(row.querySelector(".w-row-detail")).toHaveTextContent(/^widgets · uncommitted changes · /);
    expect(row).not.toHaveTextContent(/~\/widgets|\/Users\/sam\/widgets/);
    expect(row).not.toHaveTextContent("#null");
    fireEvent.click(within(section).getByRole("button", { name: "Actions for search-v2 · local work" }));
    expect(await screen.findByRole("menuitem", { name: "Restore to the list" })).toBeInTheDocument();
  }, 30_000);

  it("is headed by its branch and checkout and offers Remove but no decision, Submit, Park, or Rerun", async () => {
    const run = record();
    renderWithFakeHost({
      openOnReady: `/reviews/${NAME_RUN}`,
      status: localStatus(),
      // wooper show gives a local review no title: it has no PR on GitHub.
      shown: { [NAME_RUN]: { title: null, run: { repo: run.repo, pr: 0, head_sha: run.head_sha ?? undefined, local: LOCAL } } },
    });
    await walkthrough();
    expect(await screen.findByRole("heading", { name: "search-v2 · local work" }, SLOW)).toBeInTheDocument();
    // Under the title, as a row's details line: its repo, that it took in uncommitted changes, its size,
    // and the checkout last, the home folder wooper-status names as ~.
    const details = screen.getByRole("heading", { name: "search-v2 · local work" }).nextElementSibling;
    expect(details).toHaveTextContent(/^widgets · uncommitted changes · (.* · )?~\/widgets$/);
    expect(screen.queryByRole("link", { name: /widgets#/ })).toBeNull();
    await waitFor(() => expect(screen.queryByRole("button", { name: /^Decide/ })).toBeNull());
    for (const name of ["Park", "Rerun review"]) expect(screen.queryByRole("button", { name })).toBeNull();
    expect(screen.getByRole("button", { name: "Remove" })).toBeEnabled();
    expect(screen.queryByRole("region", { name: "Submit review" })).toBeNull();
    // The Ask panel has no Swarm, and no capture starts here.
    fireEvent.click(screen.getByRole("button", { name: /^Ask · / }));
    const panel = await screen.findByRole("complementary", { name: /^Ask about/ }, SLOW);
    expect(within(panel).queryByRole("button", { name: "Swarm" })).toBeNull();
    expect(screen.queryByRole("button", { name: /Capture/ })).toBeNull();
  }, 30_000);

  it("the Ask panel on a local review has a message box, which asks about the review", async () => {
    const run = record();
    const host = renderWithFakeHost({
      openOnReady: `/reviews/${NAME_RUN}`,
      status: localStatus(),
      shown: { [NAME_RUN]: { title: null, run: { repo: run.repo, pr: 0, head_sha: run.head_sha ?? undefined, local: LOCAL } } },
      answer: (question) => `Answer to ${question}`,
    });
    await walkthrough();
    fireEvent.click(screen.getByRole("button", { name: /^Ask · / }));
    const panel = await screen.findByRole("complementary", { name: /^Ask about/ }, SLOW);
    expect(panel).not.toHaveTextContent("ask from the agent with wooper review-local-work");
    fireEvent.input(within(panel).getByRole("textbox", { name: "Question" }), { target: { value: "Why a new slug?" } });
    flush();
    fireEvent.click(within(panel).getByRole("button", { name: /^Ask/ }));
    await within(panel).findByText("Answer to Why a new slug?", undefined, SLOW);
    expect(host.calls("ask")[0]).toEqual([NAME_RUN, "Why a new slug?", "--json"]);
  }, 30_000);

  it("on a local review, selecting text offers Ask but not Comment", async () => {
    const run = record();
    renderWithFakeHost({
      openOnReady: `/reviews/${NAME_RUN}`,
      status: localStatus(),
      shown: { [NAME_RUN]: { title: null, run: { repo: run.repo, pr: 0, head_sha: run.head_sha ?? undefined, local: LOCAL } } },
    });
    await walkthrough();
    const text = document.createTreeWalker(screen.getByRole("region", { name: "Description" }).querySelector("p")!, NodeFilter.SHOW_TEXT).nextNode()!;
    const range = document.createRange();
    range.setStart(text, 0);
    range.setEnd(text, 23);
    document.getSelection()!.removeAllRanges();
    document.getSelection()!.addRange(range);
    fireEvent.mouseUp(text.parentElement!);
    const bar = await screen.findByRole("toolbar", { name: "Selected text" });
    expect(within(bar).getByRole("button", { name: "Ask A" })).toBeInTheDocument();
    expect(within(bar).queryByRole("button", { name: "Comment C" })).toBeNull();
    fireEvent.click(within(bar).getByRole("button", { name: "Ask A" }));
    const panel = await screen.findByRole("complementary", { name: /^Ask about/ }, SLOW);
    expect(panel).toHaveTextContent("Selected in Description");
    expect(within(panel).getByRole("textbox", { name: "Question" })).toHaveAttribute("placeholder", "Ask about the selected text");
    document.getSelection()!.removeAllRanges();
  }, 30_000);

  it("offers Review again as a follow-up once it finished, which starts one of its run alone", async () => {
    const run = record();
    const host = renderWithFakeHost({
      openOnReady: `/reviews/${NAME_RUN}`,
      status: localStatus(),
      shown: { [NAME_RUN]: { title: null, run: { repo: run.repo, pr: 0, head_sha: run.head_sha ?? undefined, local: LOCAL } } },
    });
    await walkthrough();
    fireEvent.click(await screen.findByRole("button", { name: "Review again as a follow-up" }, SLOW));
    await waitFor(() => expect(host.calls("local-follow-up")).toEqual([[NAME_RUN]]));
    expect(await screen.findByText("Started a follow-up review of the checkout's work as it is now, which checks this review's findings.")).toBeInTheDocument();
  }, 30_000);

  it("while it runs, is named by its branch as local work, never as a pull request", async () => {
    const run = record();
    const running = localStatus();
    renderWithFakeHost({
      openOnReady: `/reviews/${NAME_RUN}`,
      status: { ...running, reviews: running.reviews!.map((r) => (r.run_id === NAME_RUN ? { ...r, outcome: "running", ended_at: null, verdict: null, findings: 0 } : r)) },
      // A local review's run.json has no PR number.
      shown: { [NAME_RUN]: { title: null, outcome: "running", findings: null, drafts: null, overview: null, run: { repo: run.repo, local: LOCAL } } },
    });
    const card = await screen.findByText(/Its findings open here when it finishes\./, {}, SLOW);
    expect(card).toHaveTextContent(/^Wooper is reviewing your local work on search-v2 at [0-9a-f]{7}\. /);
    // A review still running has no findings to follow up on yet.
    expect(screen.queryByRole("button", { name: "Review again as a follow-up" })).toBeNull();
    expect(screen.getAllByRole("heading", { name: "search-v2 · local work" }).length).toBeGreaterThan(0);
    expect(document.body).not.toHaveTextContent(/undefined|#null|#0\b/);
  }, 30_000);

  it("lists each branch's waiting review under the cause that holds it back, named as local work", async () => {
    const all = status();
    const docker = all.reviews.find((r) => r.cause?.id === "docker_unavailable")!.cause;
    const held = (run_id: string, local: LocalWork) => ({
      ...all.reviews.find((r) => r.run_id === NAME_RUN)!,
      run_id,
      pr: null,
      url: null,
      title: `${local.branch} · local work`,
      outcome: "waiting" as const,
      cause: docker,
      local,
    });
    const LOCAL_B: LocalWork = { path: "/Users/sam/widgets-2", branch: "search-v3", snapshot: false };
    renderWithFakeHost({
      openOnReady: "/causes/docker_unavailable",
      status: { reviews: [held("20310727T030000Z-local", LOCAL), held("20310727T020000Z-local", LOCAL_B)], items: all.items.filter((i) => i.id !== NAME_RUN) },
    });
    const list = await screen.findByRole("list", { name: "Reviews it holds back" }, SLOW);
    expect(within(list).getAllByRole("button").map((b) => b.textContent)).toEqual([
      "search-v2 · local workwidgets · uncommitted changes",
      "search-v3 · local workwidgets",
    ]);
  }, 30_000);
});
