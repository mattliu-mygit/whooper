import { fireEvent as dom, screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";
import * as fixtures from "./fixtures";
import { renderWithFakeHost } from "./test/connect";

// The reviews that wait to start in Reviewing move in the queue: a drag by a row's handle, with a line
// where it would go, Alt+↑ and Alt+↓ on the row, and Move to top, up, and down in its ⋯ menu, each
// within its round, and a later round's up into the running round's, which Whooper pulls it into. The
// list shows the move at once, then whooper queue move saves it; a move that fails puts the row back
// and says why, on the row when Whooper held it out of the running round. A running review has no
// handle: it finishes first.

const click = (element: Element) => (dom.click(element), flush());
const PR = (pr: number) => `example-org/widgets#${pr}`;

/** The titles of Reviewing's rows, in order. */
const titles = (list: HTMLElement) => [...list.querySelectorAll(".w-row-title")].map((title) => title.textContent);
const rowOf = (list: HTMLElement, pr: number) => list.querySelector(`[data-row="queued:${PR(pr)}"]`) as HTMLElement;

async function open(options: Parameters<typeof renderWithFakeHost>[0] = {}) {
  const host = renderWithFakeHost({ openOnReady: "/", status: fixtures.queuedReviews(), ...options });
  const reviewing = await screen.findByRole("list", { name: "Reviewing" });
  await waitFor(() => expect(titles(reviewing)).toHaveLength(5));
  return { host, reviewing };
}

/** Lays out Reviewing's entries 50 pixels apart, 40 high, in order, as a browser would. */
function layOut() {
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
    const entries = [...document.querySelectorAll('[data-section="reviewing"] [data-row], [data-section="reviewing"] [data-group]')];
    const top = entries.indexOf(this) * 50;
    return { top, bottom: top + 40, height: 40, left: 0, right: 600, width: 600, x: 0, y: top, toJSON: () => ({}) } as DOMRect;
  });
}

afterEach(() => vi.restoreAllMocks());

describe("moving reviews in the queue", () => {
  it("keeps running reviews fixed above a Queued line, and gives each waiting row a handle", async () => {
    const { reviewing } = await open();
    const running = reviewing.querySelector('[data-row="20310727T014000Z-120"]') as HTMLElement;
    expect(within(running).queryByRole("button", { name: /^Reorder / })).toBeNull();
    const line = reviewing.querySelector(".w-queue-head")!;
    expect(line).toHaveTextContent("Queued · they start in this order as the running reviews finish");
    expect(line.nextElementSibling).toBe(rowOf(reviewing, 150));
    for (const pr of [150, 151, 152, 160]) expect(within(rowOf(reviewing, pr)).getByRole("button", { name: `Reorder PR ${pr}` })).toBeInTheDocument();
  });

  it("drags a row by its handle, with a line where it goes, within its round", async () => {
    const { host, reviewing } = await open();
    layOut();
    const handle = within(rowOf(reviewing, 152)).getByRole("button", { name: "Reorder PR 152" });
    // Entries: 120 at 0, 150 at 50, 151 at 100, 152 at 150, 160 at 200.
    dom.pointerDown(handle, { button: 0, pointerId: 1, clientY: 170 });
    flush();
    expect(rowOf(reviewing, 152)).toHaveAttribute("data-dragging");
    dom.pointerMove(document, { pointerId: 1, clientY: 60 });
    flush();
    expect(rowOf(reviewing, 150)).toHaveAttribute("data-drop", "before");
    // Past the next round's row it stays in its round, where it is already last: no line.
    dom.pointerMove(document, { pointerId: 1, clientY: 400 });
    flush();
    expect(reviewing.querySelector("[data-drop]")).toBeNull();
    dom.pointerMove(document, { pointerId: 1, clientY: 60 });
    dom.pointerUp(document, { pointerId: 1, clientY: 60 });
    flush();
    expect(reviewing.querySelector("[data-drop]")).toBeNull();
    expect(titles(reviewing).slice(1)).toEqual(["PR 152", "PR 150", "PR 151", "PR 160"]);
    await waitFor(() => expect(host.calls("queue-move")).toEqual([[PR(152), "--before", PR(150), "--json"]]));

    // To the bottom of its round, it goes before the next round's first.
    layOut();
    dom.pointerDown(within(rowOf(reviewing, 150)).getByRole("button", { name: "Reorder PR 150" }), { button: 0, pointerId: 2, clientY: 110 });
    dom.pointerMove(document, { pointerId: 2, clientY: 180 });
    flush();
    expect(rowOf(reviewing, 151)).toHaveAttribute("data-drop", "after");
    dom.pointerUp(document, { pointerId: 2, clientY: 180 });
    flush();
    await waitFor(() => expect(host.calls("queue-move")[1]).toEqual([PR(150), "--before", PR(160), "--json"]));
    await waitFor(() => expect(titles(reviewing).slice(1)).toEqual(["PR 152", "PR 151", "PR 150", "PR 160"]));
  });

  it("leaves a row where it was when the drag ends with Escape or where it started", async () => {
    const { host, reviewing } = await open();
    layOut();
    const handle = within(rowOf(reviewing, 152)).getByRole("button", { name: "Reorder PR 152" });
    dom.pointerDown(handle, { button: 0, pointerId: 1, clientY: 170 });
    dom.pointerMove(document, { pointerId: 1, clientY: 60 });
    dom.keyDown(document, { key: "Escape" });
    dom.pointerUp(document, { pointerId: 1, clientY: 60 });
    flush();
    dom.pointerDown(handle, { button: 0, pointerId: 2, clientY: 170 });
    dom.pointerMove(document, { pointerId: 2, clientY: 172 });
    flush();
    expect(reviewing.querySelector("[data-drop]")).toBeNull();
    dom.pointerUp(document, { pointerId: 2, clientY: 172 });
    flush();
    expect(titles(reviewing).slice(1)).toEqual(["PR 150", "PR 151", "PR 152", "PR 160"]);
    expect(host.calls("queue-move")).toEqual([]);
  });

  it("moves the focused row with Alt+↑ and Alt+↓, keeping the focus on it, within its round", async () => {
    const { host, reviewing } = await open();
    const button = rowOf(reviewing, 151).querySelector(".w-row-open") as HTMLButtonElement;
    button.focus();
    dom.keyDown(button, { key: "ArrowUp", altKey: true });
    flush();
    expect(titles(reviewing).slice(1)).toEqual(["PR 151", "PR 150", "PR 152", "PR 160"]);
    expect(document.activeElement).toBe(button);
    expect(rowOf(reviewing, 151)).toHaveAttribute("data-selected");
    await waitFor(() => expect(host.calls("queue-move")).toEqual([[PR(151), "--before", PR(150), "--json"]]));
    // At the top of its round it stays.
    dom.keyDown(button, { key: "ArrowUp", altKey: true });
    flush();
    dom.keyDown(button, { key: "ArrowDown", altKey: true });
    dom.keyDown(button, { key: "ArrowDown", altKey: true });
    flush();
    expect(titles(reviewing).slice(1)).toEqual(["PR 150", "PR 152", "PR 151", "PR 160"]);
    // At the bottom of its round it stays too: the next round's review starts after it whatever the order.
    dom.keyDown(button, { key: "ArrowDown", altKey: true });
    flush();
    await waitFor(() => expect(host.calls("queue-move")).toHaveLength(3));
    expect(host.calls("queue-move").slice(1)).toEqual([
      [PR(151), "--before", PR(152), "--json"],
      [PR(151), "--before", PR(160), "--json"],
    ]);
    await waitFor(() => expect(titles(reviewing).slice(1)).toEqual(["PR 150", "PR 152", "PR 151", "PR 160"]));
  });

  it("offers Move to top, up, and down in a row's ⋯ menu where they apply", async () => {
    const { host, reviewing } = await open();
    const items = async (pr: number) => {
      click(within(rowOf(reviewing, pr)).getByRole("button", { name: `Actions for PR ${pr}` }));
      await screen.findByRole("menuitem", { name: "Open" });
      const names = screen.getAllByRole("menuitem").map((item) => item.textContent);
      dom.keyDown(document.activeElement ?? document.body, { key: "Escape" });
      flush();
      await waitFor(() => expect(screen.queryAllByRole("menuitem")).toHaveLength(0));
      return names;
    };
    expect(await items(150)).toEqual(["Open", "Select", "Move down⌥↓", "Take off the queue"]);
    // The next round's only review moves up into the running round's queue.
    expect(await items(160)).toEqual(["Open", "Select", "Move to top", "Move up⌥↑", "Take off the queue"]);
    click(within(rowOf(reviewing, 152)).getByRole("button", { name: "Actions for PR 152" }));
    click(await screen.findByRole("menuitem", { name: /^Move to top/ }));
    await waitFor(() => expect(titles(reviewing).slice(1)).toEqual(["PR 152", "PR 150", "PR 151", "PR 160"]));
    await waitFor(() => expect(host.calls("queue-move")).toEqual([[PR(152), "--before", PR(150), "--json"]]));
  });

  it("takes a waiting review off the queue from its ⋯ menu, by its PR", async () => {
    const { host, reviewing } = await open();
    click(within(rowOf(reviewing, 151)).getByRole("button", { name: "Actions for PR 151" }));
    click(await screen.findByRole("menuitem", { name: "Take off the queue" }));
    await waitFor(() => expect(host.calls("queue-remove")).toEqual([[PR(151)]]));
    await waitFor(() => expect(titles(reviewing)).not.toContain("PR 151"));
    expect(titles(reviewing)).toHaveLength(4);
  });

  it("puts a row back and says why when Whooper refuses the move", async () => {
    let release!: () => void;
    const { reviewing } = await open({
      refuse: (action) => (action === "queue-move" ? "whooper queue move: example-org/widgets#152 has no review waiting to start" : null),
      wait: (action) => (action === "queue-move" ? new Promise<void>((go) => (release = go)) : undefined),
    });
    const button = rowOf(reviewing, 152).querySelector(".w-row-open") as HTMLButtonElement;
    button.focus();
    dom.keyDown(button, { key: "ArrowUp", altKey: true });
    flush();
    expect(titles(reviewing).slice(1)).toEqual(["PR 150", "PR 152", "PR 151", "PR 160"]);
    await waitFor(() => expect(release).toBeDefined());
    release();
    await waitFor(() => expect(titles(reviewing).slice(1)).toEqual(["PR 150", "PR 151", "PR 152", "PR 160"]));
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Failed: “PR 152” stays where it was: whooper queue move: example-org/widgets#152 has no review waiting to start",
    );
  });

  it("drags a next round's row up into the running round's queue, or to its end", async () => {
    const { host, reviewing } = await open();
    layOut();
    const handle = within(rowOf(reviewing, 160)).getByRole("button", { name: "Reorder PR 160" });
    // Entries: 120 at 0, 150 at 50, 151 at 100, 152 at 150, 160 at 200, each 40 high.
    dom.pointerDown(handle, { button: 0, pointerId: 1, clientY: 220 });
    // Just under PR 152, the running round's last: its end.
    dom.pointerMove(document, { pointerId: 1, clientY: 192 });
    flush();
    expect(rowOf(reviewing, 152)).toHaveAttribute("data-drop", "after");
    // Just over its own top: it stays.
    dom.pointerMove(document, { pointerId: 1, clientY: 199 });
    flush();
    expect(reviewing.querySelector("[data-drop]")).toBeNull();
    dom.pointerMove(document, { pointerId: 1, clientY: 102 });
    flush();
    expect(rowOf(reviewing, 151)).toHaveAttribute("data-drop", "before");
    dom.pointerUp(document, { pointerId: 1, clientY: 102 });
    flush();
    expect(titles(reviewing).slice(1)).toEqual(["PR 150", "PR 160", "PR 151", "PR 152"]);
    await waitFor(() => expect(host.calls("queue-move")).toEqual([[PR(160), "--before", PR(151), "--json"]]));
    // Whooper's queue, read again, holds it in the running round, where it now moves like the rest.
    await waitFor(() => expect(within(rowOf(reviewing, 160)).getByText(/starts next/)).toBeInTheDocument());
    expect(titles(reviewing).slice(1)).toEqual(["PR 150", "PR 160", "PR 151", "PR 152"]);
    click(within(rowOf(reviewing, 160)).getByRole("button", { name: "Actions for PR 160" }));
    await screen.findByRole("menuitem", { name: "Open" });
    expect(screen.getAllByRole("menuitem").map((item) => item.textContent)).toEqual(["Open", "Select", "Move to top", "Move up⌥↑", "Move down⌥↓", "Take off the queue"]);
  });

  it("moves the next round's top row to the end of the running round's queue with Alt+↑, and Move to top puts it first", async () => {
    const { host, reviewing } = await open();
    const button = rowOf(reviewing, 160).querySelector(".w-row-open") as HTMLButtonElement;
    button.focus();
    dom.keyDown(button, { key: "ArrowUp", altKey: true });
    flush();
    expect(titles(reviewing).slice(1)).toEqual(["PR 150", "PR 151", "PR 152", "PR 160"]);
    expect(document.activeElement).toBe(button);
    await waitFor(() => expect(host.calls("queue-move")).toEqual([[PR(160), "--after", PR(152), "--json"]]));
    // In the running round now, Alt+↑ moves it among that round's reviews.
    dom.keyDown(button, { key: "ArrowUp", altKey: true });
    flush();
    expect(titles(reviewing).slice(1)).toEqual(["PR 150", "PR 151", "PR 160", "PR 152"]);
    await waitFor(() => expect(host.calls("queue-move")[1]).toEqual([PR(160), "--before", PR(152), "--json"]));
    // Down past the running round's last it stays in that round: no move reaches the next round.
    dom.keyDown(button, { key: "ArrowDown", altKey: true });
    dom.keyDown(button, { key: "ArrowDown", altKey: true });
    flush();
    await waitFor(() => expect(host.calls("queue-move")).toHaveLength(3));
    expect(host.calls("queue-move")[2]).toEqual([PR(160), "--bottom", "--json"]);
    await waitFor(() => expect(titles(reviewing).slice(1)).toEqual(["PR 150", "PR 151", "PR 152", "PR 160"]));
    expect(rowOf(reviewing, 160).querySelector(".w-drag")).not.toBeNull();
  });

  it("puts the next round's row first with Move to top", async () => {
    const { host, reviewing } = await open();
    click(within(rowOf(reviewing, 160)).getByRole("button", { name: "Actions for PR 160" }));
    click(await screen.findByRole("menuitem", { name: /^Move to top/ }));
    await waitFor(() => expect(titles(reviewing).slice(1)).toEqual(["PR 160", "PR 150", "PR 151", "PR 152"]));
    await waitFor(() => expect(host.calls("queue-move")).toEqual([[PR(160), "--before", PR(150), "--json"]]));
  });

  it("puts a next round's row back and says on it why Whooper kept it out of the running round", async () => {
    const { host, reviewing } = await open({
      refuse: (action, args) =>
        action === "queue-move" && args.includes("--after")
          ? "whooper queue move: example-org/widgets#160 can't start this round: outside review hours (10:00–18:00)"
          : null,
    });
    const button = rowOf(reviewing, 160).querySelector(".w-row-open") as HTMLButtonElement;
    button.focus();
    dom.keyDown(button, { key: "ArrowUp", altKey: true });
    flush();
    await waitFor(() => expect(host.calls("queue-move")).toHaveLength(1));
    await waitFor(() => expect(within(rowOf(reviewing, 160)).getByText("Can't start this round: outside review hours (10:00–18:00)")).toBeInTheDocument());
    expect(titles(reviewing).slice(1)).toEqual(["PR 150", "PR 151", "PR 152", "PR 160"]);
    expect(screen.queryByRole("alert")).toBeNull();
    // The next move clears it.
    click(within(rowOf(reviewing, 160)).getByRole("button", { name: "Actions for PR 160" }));
    click(await screen.findByRole("menuitem", { name: /^Move to top/ }));
    await waitFor(() => expect(within(rowOf(reviewing, 160)).queryByText(/Can't start this round/)).toBeNull());
    await waitFor(() => expect(host.calls("queue-move")[1]).toEqual([PR(160), "--before", PR(150), "--json"]));
  });
});
