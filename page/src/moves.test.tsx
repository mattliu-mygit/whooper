import { fireEvent as dom, screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";
import * as fixtures from "./fixtures";
import type { WhooperStatus } from "./protocol";
import { renderWithFakeHost } from "./test/connect";

// A row drags by its handle from one section to another, and the drop runs the action the row's ⋯
// menu has for that move: Parked parks it, Reviewing's queue reruns it, Done marks it done, and Ready
// to approve or Needs a look unpark it or take it off the queue. A drop with no action shows no line
// and sends nothing; Escape leaves the row. The line then says where the row landed, with Undo.

const LOOK = "20310727T011502Z-107";
const PARKED = "20310727T010246Z-101";
const DONE = "20310727T005510Z-109";
const RUNNING = "20310727T014000Z-120";
const PR = (pr: number) => `example-org/widgets#${pr}`;

/** The fixture's reviews and queue as whooper status gives them: Mark done on each that ends and waits
 * on the user, PR 101 parked, PR 109 marked done, and PR 107's re-review queued behind PRs 150-152. */
function moving(): Partial<WhooperStatus> {
  const base = fixtures.queuedReviews();
  return {
    reviews: base.reviews.map((review) =>
      review.run_id === PARKED ? { ...review, hold: "parked" as const } : review.run_id === DONE ? { ...review, hold: "done" as const } : review,
    ),
    items: base.items.map((item) => (["ready", "look", "failed"].includes(item.group) ? { ...item, actions: [...(item.actions ?? []), "done"] } : item)),
    queued: [...(base.queued ?? []), { ...fixtures.queuedReview(107, "this-round", 3), kind: "re-review", title: "PR 107 re-review", run_id: LOOK }],
  };
}

async function open(status = moving()) {
  const host = renderWithFakeHost({ openOnReady: "/", status });
  await screen.findByRole("list", { name: "Parked" });
  return host;
}

const sectionIds = () => [...document.querySelectorAll<HTMLElement>("[data-section]")].map((section) => section.dataset.section);

/** Lays out the sections 1000 pixels apart, 900 high, in order, as a browser would. */
function layOut() {
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
    const at = [...document.querySelectorAll("[data-section]")].indexOf(this);
    const top = at < 0 ? -1000 : at * 1000;
    return { top, bottom: top + 900, height: 900, left: 0, right: 600, width: 600, x: 0, y: top, toJSON: () => ({}) } as DOMRect;
  });
}

const rowOf = (id: string) => document.querySelector(`[data-row="${id}"]`) as HTMLElement;
const sectionOf = (id: string) => document.querySelector(`[data-section="${id}"]`) as HTMLElement;

/** Starts a drag of row by its handle and moves it over the section to, as laid out once the sections
 * it can go to show; returns what lets go. */
function drag(row: string, to: string) {
  layOut();
  dom.pointerDown(rowOf(row).querySelector(".w-drag")!, { button: 0, pointerId: 1, clientY: -500 });
  flush();
  const y = sectionIds().indexOf(to) * 1000 + 450;
  dom.pointerMove(document, { pointerId: 1, clientY: y });
  flush();
  return () => {
    dom.pointerUp(document, { pointerId: 1, clientY: y });
    flush();
  };
}

afterEach(() => vi.restoreAllMocks());

describe("moving reviews between sections", () => {
  it("shows Parked with its count, out of the count that waits on you", async () => {
    await open();
    expect(sectionOf("parked")).toHaveTextContent("Parked · 1");
    expect(within(screen.getByRole("list", { name: "Parked" })).getByText("refactor(cache): separate the cache configuration")).toBeInTheDocument();
    // Of Ready to approve's 2, Needs a look's 1, and none failed: PR 101 is parked, and PR 109 done.
    expect(screen.getByText("3 waiting on you")).toBeInTheDocument();
  });

  // Each cell of the table: the row, the section it drops on, and the call that sends.
  it.each([
    ["Ready to approve to Parked", fixtures.NAME_RUN, "parked", "park", [fixtures.NAME_RUN]],
    ["Ready to approve to the queue", fixtures.NAME_RUN, "reviewing", "rerun", [fixtures.NAME_RUN]],
    ["Needs a look to Done", LOOK, "done", "done", [LOOK]],
    ["queued to Parked, by its PR's review", `queued:${PR(107)}`, "parked", "park", [LOOK]],
    ["queued to Needs a look", `queued:${PR(150)}`, "look", "unqueue", [PR(150)]],
    ["queued to Done", `queued:${PR(150)}`, "done", "unqueue", [PR(150)]],
    ["Parked to the queue", PARKED, "reviewing", "rerun", [PARKED]],
    ["Parked to Needs a look", PARKED, "look", "park", [PARKED, "--undo"]],
    ["Parked to Done", PARKED, "done", "done", [PARKED]],
    ["Done to Parked", DONE, "parked", "park", [DONE]],
    ["Done to the queue", DONE, "reviewing", "rerun", [DONE]],
    ["running to Parked", RUNNING, "parked", "park", [RUNNING]],
  ])("drops %s", async (_, row, to, action, args) => {
    const host = await open();
    const release = drag(row, to);
    expect(sectionOf(to)).toHaveAttribute("data-drop", "into");
    release();
    expect(document.querySelector("[data-drop]")).toBeNull();
    await waitFor(() => expect(host.calls(action)).toEqual([args]));
  });

  it.each([
    ["Done to Needs a look", DONE, "look"],
    ["running to Done", RUNNING, "done"],
    ["a request's queued review, which has no review to park, to Parked", `queued:${PR(150)}`, "parked"],
    ["Ready to approve to Needs a look", fixtures.NAME_RUN, "look"],
  ])("shows no line and sends nothing for %s", async (_, row, to) => {
    const host = await open();
    const release = drag(row, to);
    expect(document.querySelector("[data-drop]")).toBeNull();
    release();
    await new Promise((go) => setTimeout(go, 50));
    for (const action of ["park", "rerun", "done", "unqueue", "queue-move"]) expect(host.calls(action)).toEqual([]);
  });

  it("shows the empty sections a row can go to only while it drags, and Escape sends nothing", async () => {
    // PR 109's review not marked done, Done is empty.
    const host = await open({ ...moving(), reviews: moving().reviews!.map((review) => (review.run_id === DONE ? { ...review, hold: null } : review)) });
    expect(sectionIds()).not.toContain("done");
    drag(LOOK, "parked");
    // Needs a look's review can go to Parked, the queue, and Done; Done shows while it drags.
    expect(sectionIds()).toEqual(expect.arrayContaining(["parked", "reviewing", "done"]));
    dom.keyDown(document, { key: "Escape" });
    flush();
    expect(document.querySelector("[data-drop]")).toBeNull();
    expect(sectionIds()).not.toContain("done");
    dom.pointerUp(document, { pointerId: 1, clientY: 450 });
    flush();
    await new Promise((go) => setTimeout(go, 50));
    expect(host.calls("park")).toEqual([]);
  });

  it("says where the row landed, and Undo sends the undo", async () => {
    const host = await open();
    drag(LOOK, "parked")();
    await waitFor(() => expect(screen.getByRole("status")).toHaveTextContent("Moved #107 to Parked."));
    await waitFor(() => expect(within(screen.getByRole("list", { name: "Parked" })).getByText("fix(store): make writers honor version constraints")).toBeInTheDocument());
    // A parked PR's queued re-review waits for no round.
    expect(rowOf(`queued:${PR(107)}`)).toBeNull();
    await waitFor(() => expect(within(screen.getByRole("status").parentElement!).getByRole("button", { name: "Undo" })).toBeEnabled());
    dom.click(within(screen.getByRole("status").parentElement!).getByRole("button", { name: "Undo" }));
    await waitFor(() => expect(host.calls("park")).toEqual([[LOOK], [LOOK, "--undo"]]));
    await waitFor(() => expect(within(screen.getByRole("list", { name: "Needs a look" })).getByText("fix(store): make writers honor version constraints")).toBeInTheDocument());

    // Once the buttons are free again.
    await waitFor(() => expect(within(sectionOf("parked")).getByRole("button", { name: "Remove" })).toBeEnabled());
    drag(PARKED, "look")();
    // Unparked, it goes back to the section its review puts it in, whichever it was dropped on.
    await waitFor(() => expect(screen.getByRole("status")).toHaveTextContent("Moved #101 back to Ready to approve."));
  });

  it("parks a request with no review by its PR, keeps it in Parked, and Undo or a drop on the queue brings it back", async () => {
    const host = await open();
    dom.click(await screen.findByRole("button", { name: "Request a review" }));
    flush();
    const box = screen.getByRole("region", { name: "Request a review" });
    dom.input(within(box).getByRole("textbox", { name: "Pull requests to review" }), { target: { value: "#302" } });
    flush();
    dom.click(within(box).getByRole("button", { name: "Find" }));
    flush();
    dom.click(await within(box).findByRole("button", { name: "Queue 3 reviews" }));
    flush();
    const request = `request:${PR(302)}`;
    await waitFor(() => expect(within(sectionOf("reviewing")).getByText("Write ledger rows from the ingest worker")).toBeInTheDocument());
    await waitFor(() => expect(screen.getByRole("button", { name: "Request a review" })).toBeEnabled());

    drag(request, "parked")();
    await waitFor(() => expect(host.calls("park")).toEqual([[PR(302)]]));
    await waitFor(() => expect(sectionOf("parked").querySelector(`[data-row="${request}"]`)).not.toBeNull());
    expect(rowOf(request)).toHaveTextContent("parked");
    await waitFor(() => expect(screen.getByRole("button", { name: "Undo" })).toBeEnabled());
    dom.click(screen.getByRole("button", { name: "Undo" }));
    await waitFor(() => expect(host.calls("park")).toEqual([[PR(302)], [PR(302), "--undo"]]));
    await waitFor(() => expect(sectionOf("reviewing").querySelector(`[data-row="${request}"]`)).not.toBeNull());

    // Parked again, its ⋯ menu unparks it or reruns it, and it moves only back into the queue, where
    // a drop reruns it.
    const free = () => waitFor(() => expect(within(sectionOf("parked")).getByRole("button", { name: /^Remove/ })).toBeEnabled());
    await free();
    drag(request, "parked")();
    await waitFor(() => expect(sectionOf("parked").querySelector(`[data-row="${request}"]`)).not.toBeNull());
    await free();
    dom.click(within(rowOf(request)).getByRole("button", { name: /^Actions for / }));
    flush();
    expect((await screen.findAllByRole("menuitem")).map((item) => item.textContent)).toEqual(["Open", "Select", "Unpark", "Rerun"]);
    dom.keyDown(document.activeElement!, { key: "Escape" });
    flush();
    const release = drag(request, "look");
    expect(document.querySelector("[data-drop]")).toBeNull();
    release();
    drag(request, "reviewing")();
    await waitFor(() => expect(host.calls("rerun")).toEqual([[PR(302)]]));
    await waitFor(() => expect(sectionOf("reviewing").querySelector(`[data-row="${request}"]`)).not.toBeNull());
    expect(host.calls("park")).toEqual([[PR(302)], [PR(302), "--undo"], [PR(302)]]);
  });

  it("moves a row by the same actions from its ⋯ menu", async () => {
    const host = await open();
    dom.click(within(rowOf(`queued:${PR(107)}`)).getByRole("button", { name: "Actions for PR 107 re-review" }));
    flush();
    dom.click(await screen.findByRole("menuitem", { name: "Park" }));
    await waitFor(() => expect(host.calls("park")).toEqual([[LOOK]]));
  });
});
