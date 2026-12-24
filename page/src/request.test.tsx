import { fireEvent as dom, screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { describe, expect, it } from "vitest";
import { requestStack } from "./fixtures";
import type { RequestedPr } from "./protocol";
import { renderWithFakeHost } from "./test/connect";
import { getStatus } from "./test/status";

// The Reviews tab's Request a review, against the fake host, which finds an invented stack of four in
// example-org/widgets (fixtures.requestStack), the first already reviewed at its head.

const click = (element: Element) => (dom.click(element), flush());

/** A call the fake host holds until `open`. */
function gate() {
  let open!: () => void;
  const promise = new Promise<void>((resolve) => (open = resolve));
  return { promise, open };
}

async function openBox() {
  click(await screen.findByRole("button", { name: "Request a review" }));
  return screen.getByRole("region", { name: "Request a review" });
}

function ask(box: HTMLElement, text: string) {
  const field = within(box).getByRole("textbox", { name: "Pull requests to review" });
  dom.input(field, { target: { value: text } });
  flush();
  click(within(box).getByRole("button", { name: "Find" }));
}

const rowsOf = (list: HTMLElement) =>
  [...list.querySelectorAll<HTMLElement>(".w-request-row")].map((row) => [
    row.querySelector(".w-request-place")!.textContent,
    row.querySelector(".w-row-title")!.textContent,
    row.querySelector(".w-row-detail")!.textContent,
    row.querySelector<HTMLInputElement>("input")!.checked,
  ]);

describe("Request a review", () => {
  it("opens on a click with the field focused, and Escape closes it", async () => {
    renderWithFakeHost({ openOnReady: "/" });
    const box = await openBox();
    const field = within(box).getByRole("textbox", { name: "Pull requests to review" });
    await waitFor(() => expect(document.activeElement).toBe(field));
    dom.keyDown(field, { key: "Escape" });
    flush();
    expect(screen.queryByRole("region", { name: "Request a review" })).toBeNull();
  });

  it("says it is finding the stack at once, then lists the stack bottom first with the reviewed PR unchecked", async () => {
    const held = gate();
    const host = renderWithFakeHost({ openOnReady: "/", wait: (action) => (action === "request" ? held.promise : undefined) });
    const box = await openBox();
    ask(box, "the ledger rows stack by jamie");
    expect(getStatus(box.parentElement!)).toHaveTextContent("Finding the stack…");
    held.open();
    const list = await within(box).findByRole("list", { name: "Pull requests found" });
    expect(rowsOf(list)).toEqual([
      ["1 of 4", "Add the ledger rows table", "widgets#301 · @jamie · open · reviewed at this head", false],
      ["2 of 4", "Write ledger rows from the ingest worker", "widgets#302 · @jamie · open", true],
      ["3 of 4", "Read ledger rows in the rows query", "widgets#303 · @jamie · open", true],
      ["4 of 4", "Show ledger rows in the runs table", "widgets#304 · @jamie · open", true],
    ]);
    expect(within(box).getByRole("button", { name: "Queue 3 reviews" })).toBeEnabled();
    // The text follows "--", so a request that starts with "-" is still text.
    expect(host.calls("request")).toEqual([["--", "the ledger rows stack by jamie"]]);
  });

  it("queues the checked PRs with one button, which then show in Reviewing as queued, in one stack group", async () => {
    const host = renderWithFakeHost({ openOnReady: "/" });
    const box = await openBox();
    ask(box, "#302");
    const list = await within(box).findByRole("list", { name: "Pull requests found" });
    // Uncheck the top one: two reviews.
    click(within(list).getByRole("checkbox", { name: "Queue Show ledger rows in the runs table" }));
    // Queueing starts them, so one button does it.
    expect(within(box).queryByRole("button", { name: "Queue and run now" })).toBeNull();
    click(within(box).getByRole("button", { name: "Queue 2 reviews" }));
    await waitFor(() => expect(screen.getByText("Queued 2 reviews; they start as slots free.")).toBeInTheDocument());
    expect(screen.queryByRole("region", { name: "Request a review" })).toBeNull();
    // whooper request reads the same stack again by its references, and queues the two picks.
    expect(host.calls("request")[1]).toEqual([
      "example-org/widgets#301 example-org/widgets#302 example-org/widgets#303 example-org/widgets#304",
      "--queue",
      "--rereview",
      "--pick",
      "example-org/widgets#302",
      "--pick",
      "example-org/widgets#303",
    ]);
    const reviewing = await screen.findByRole("list", { name: "Reviewing" });
    const row = reviewing.querySelector<HTMLElement>('[data-row="request:example-org/widgets#302"]')!;
    expect(row.querySelector(".w-row-title")).toHaveTextContent("Write ledger rows from the ingest worker");
    // The two queued PRs are one stack among the list's PRs, which shows as one group, bottom first.
    expect(row.querySelector(".w-row-detail")).toHaveTextContent(/^1 of 2 · widgets#302 · Review queued · starts next · \+80 −2 · 3 files$/);
    expect(reviewing.querySelector('[data-stack="example-org/widgets#302"] .w-stack-open')).toHaveTextContent(/^Stack · 2 PRs · jamie\/ledger-rows-1 · by @jamie$/);
    expect(reviewing.querySelector('[data-row="request:example-org/widgets#304"]')).toBeNull();
    expect(host.calls("check")).toEqual([]);
    // The row opens the PR on GitHub, since it has no review yet.
    click(row.querySelector(".w-row-open")!);
    await waitFor(() => expect(host.opened).toEqual(["https://github.com/example-org/widgets/pull/302"]));
  });

  it("reviews the queued PRs again after new commits unless Review again after new commits is unchecked", async () => {
    const host = renderWithFakeHost({ openOnReady: "/" });
    const box = await openBox();
    ask(box, "#302");
    await within(box).findByRole("list", { name: "Pull requests found" });
    const again = within(box).getByRole("checkbox", { name: "Review again after new commits" });
    expect(again).toBeChecked();
    click(again);
    click(within(box).getByRole("button", { name: "Queue 3 reviews" }));
    await waitFor(() => expect(host.calls("request")).toHaveLength(2));
    expect(host.calls("request")[1]).not.toContain("--rereview");
    expect(host.calls("request")[1].slice(1, 3)).toEqual(["--queue", "--pick"]);
  });

  it("takes a queued request off the queue from its row's ⋯ menu", async () => {
    const host = renderWithFakeHost({ openOnReady: "/" });
    const box = await openBox();
    ask(box, "#302");
    const list = await within(box).findByRole("list", { name: "Pull requests found" });
    click(within(list).getByRole("checkbox", { name: "Queue Show ledger rows in the runs table" }));
    click(within(box).getByRole("button", { name: "Queue 2 reviews" }));
    const reviewing = await screen.findByRole("list", { name: "Reviewing" });
    await waitFor(() => expect(reviewing.querySelector('[data-row="request:example-org/widgets#302"]')).not.toBeNull());
    const row = reviewing.querySelector<HTMLElement>('[data-row="request:example-org/widgets#302"]')!;
    click(within(row).getByRole("button", { name: /^Actions for / }));
    click(await screen.findByRole("menuitem", { name: "Take off the queue" }));
    await waitFor(() => expect(host.calls("unqueue")).toEqual([["example-org/widgets#302"]]));
    await waitFor(() => expect(reviewing.querySelector('[data-row="request:example-org/widgets#302"]')).toBeNull());
    expect(reviewing.querySelector('[data-row="request:example-org/widgets#303"]')).not.toBeNull();
  });

  it("queues 40 picks in calls of at most 64 arguments, and says which picks could not be queued", async () => {
    /** 40 open PRs of example-org/widgets, #1 to #40, none reviewed, with #40 running when queued. */
    const forty = (text: string): RequestedPr[] =>
      Array.from({ length: 40 }, (_, i) => {
        const running = text.includes("#1 ") && i === 39;
        return {
          ...requestStack()[1],
          pr: i + 1,
          url: `https://github.com/example-org/widgets/pull/${i + 1}`,
          title: `Change ${i + 1}`,
          stack: { id: i + 1, position: 1, size: 1, parent: null, children: [], base_sha: null },
          queueable: !running,
          notes: running ? ["a review of this head is running now"] : [],
        };
      });
    const host = renderWithFakeHost({ openOnReady: "/", request: forty });
    const box = await openBox();
    ask(box, "the forty");
    await within(box).findByRole("list", { name: "Pull requests found" });
    click(within(box).getByRole("button", { name: "Queue 40 reviews" }));
    await waitFor(() => expect(screen.getByText("Queued 39 reviews; they start as slots free.")).toBeInTheDocument());
    expect(screen.getByRole("alert")).toHaveTextContent("Failed: example-org/widgets#40: a review of this head is running now");
    // The references, --queue, --rereview, and 30 picks make 63 arguments; the other 10 picks go in a second call.
    expect(host.calls("request").slice(1).map((args) => args.length)).toEqual([63, 23]);
    expect(host.calls("request")[2].slice(1, 5)).toEqual(["--queue", "--rereview", "--pick", "example-org/widgets#31"]);
    expect(host.limited).toEqual([]);
  });

  it("says the reviews it queued started, and the rows say they start", async () => {
    const host = renderWithFakeHost({ openOnReady: "/", userStart: { start: "started" } });
    const box = await openBox();
    ask(box, "#301");
    await within(box).findByRole("list", { name: "Pull requests found" });
    click(within(box).getByRole("button", { name: "Queue 3 reviews" }));
    expect(getStatus()).toHaveTextContent("Starting 3 reviews…");
    await waitFor(() => expect(screen.getByText("Started 3 reviews.")).toBeInTheDocument());
    const reviewing = await screen.findByRole("list", { name: "Reviewing" });
    expect(reviewing.querySelector('[data-row="request:example-org/widgets#303"] .w-row-detail')).toHaveTextContent(
      /Review starting… · \+120 −2 · 4 files$/,
    );
    expect(host.calls("check")).toEqual([]);
  });

  it("shows a merged PR with its box disabled, and why finding or queuing failed in red", async () => {
    renderWithFakeHost({
      openOnReady: "/",
      refuse: (action, args) => (action === "request" && args.includes("--queue") ? "whooper-request: gh api graphql failed: HTTP 401" : null),
    });
    const box = await openBox();
    ask(box, "#290");
    const list = await within(box).findByRole("list", { name: "Pull requests found" });
    expect(rowsOf(list)).toEqual([["", "Drop the old rows cache", "widgets#290 · @jordan · merged on GitHub, so not queued", false]]);
    expect(within(list).getByRole("checkbox")).toBeDisabled();
    expect(within(box).getByRole("button", { name: "Queue 0 reviews" })).toBeDisabled();
    expect(screen.getByText("None of these can be queued.")).toBeInTheDocument();

    ask(box, "the frobnicator work");
    const failed = await screen.findByRole("alert");
    expect(failed).toHaveTextContent("Failed: whooper-request: the agent found no pull requests for “the frobnicator work”: none: no open pull request fits");
    expect(failed.closest("[data-failed]")?.querySelector("strong")).toHaveTextContent("Failed:");

    ask(box, "#302");
    await within(box).findByRole("list", { name: "Pull requests found" });
    click(within(box).getByRole("button", { name: "Queue 3 reviews" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Failed: whooper-request: gh api graphql failed: HTTP 401");
    // The box stays open with what it found, to try again.
    expect(within(box).getByRole("list", { name: "Pull requests found" })).toBeInTheDocument();
  });
});
