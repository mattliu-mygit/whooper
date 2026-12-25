import { fireEvent, screen, waitFor, within } from "@testing-library/dom";
import { describe, expect, it } from "vitest";
import { NAME_RUN } from "../fixtures";
import type { Capture, CaptureSide } from "../protocol";
import { SLOW, openReview, press, walkthrough } from "../test/review";
import { SIDE_MS, lineRuns } from "./Capture";
import { getStatus } from "../test/status";

const NAME = "The change, played";
const line = () => screen.queryByRole("group", { name: NAME });
/** A 1×1 PNG; the player draws boxes at the sizes capture lists, whatever the image's own. */
const PNG = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

const captured: Capture = {
  id: 1,
  chat: "07",
  status: "captured",
  summary: "The badge turns red and the count goes up.",
  problem: null,
  frames: [
    { title: "Badge", kind: "image", base: "base/1.png", head: "head/1.png", how: "chrome --window-size=40,30 /badge", note: "The corner badge.", problem: null,
      base_size: { width: 40, height: 30 }, head_size: { width: 40, height: 30 }, boxes: [{ x: 8, y: 6, width: 8, height: 12 }] },
    { title: "Count", kind: "text", base: "base/2.txt", head: "head/2.txt", how: "widgets count", problem: null, base_changed: [1], head_changed: [1, 2] },
  ],
};
const sides: Record<string, CaptureSide> = {
  [`${NAME_RUN}/1/0/base`]: { data_url: PNG, path: "/state/runs/x/captures/1/base/1.png" },
  [`${NAME_RUN}/1/0/head`]: { data_url: PNG, path: "/state/runs/x/captures/1/head/1.png" },
  [`${NAME_RUN}/1/1/base`]: { text: "name: badge\ncount: 3\n", path: "/state/runs/x/captures/1/base/2.txt" },
  [`${NAME_RUN}/1/1/head`]: { text: "name: badge\ncount: 4\nunit: items\n", path: "/state/runs/x/captures/1/head/2.txt" },
};

async function renderReview(captures: Capture[]) {
  const host = openReview(NAME_RUN, { captures }, { captureSides: sides });
  await walkthrough();
  return host;
}

describe("the change, played", () => {
  it("groups changed lines into runs, each one box", () => {
    expect(lineRuns([5, 1, 2, 7, 6])).toEqual([{ first: 1, last: 2 }, { first: 5, last: 7 }]);
    expect(lineRuns([])).toEqual([]);
  });

  it("offers Capture the change, which starts a capture agent and says it runs", async () => {
    const host = await renderReview([]);
    const found = line()!;
    expect(screen.getByRole("region", { name: "About this PR" })).toContainElement(found);
    expect(found).toHaveTextContent(`${NAME}An agent can run the change at the merge base and at the head and show both, with red boxes on what differs.`);
    expect(within(found).queryByRole("button", { name: "Play the change" })).toBeNull();
    fireEvent.click(within(found).getByRole("button", { name: "Capture the change" }));
    expect(await within(line()!).findByText("Started a capture agent; its conversation, Capture the change, is open in the Ask panel.", {}, SLOW)).toBeInTheDocument();
    // The Ask panel opens on the capture agent's conversation, as Generate fixes opens the fix agent's.
    const panel = await waitFor(() => {
      const found = document.getElementById("ask-panel");
      if (!found) throw new Error("no Ask panel yet");
      return found;
    }, SLOW);
    await waitFor(() => expect(panel).toHaveTextContent("show what this change does by running it"), SLOW);
    expect(host.calls("capture")).toEqual([[NAME_RUN, "--json"]]);
    await waitFor(() => expect(line()).toHaveTextContent("An agent is running the change at the merge base and at the head…"), SLOW);
    expect(within(line()!).queryByRole("button", { name: /Capture/ })).toBeNull();
  }, 30_000);

  it("says why a capture showed nothing, or failed, with Capture again", async () => {
    await renderReview([{ ...captured, status: "not_showable", summary: "It only renames a type.", frames: [] }]);
    expect(line()).toHaveTextContent(`${NAME}Nothing to show: It only renames a type.`);
    expect(within(line()!).getByRole("button", { name: "Capture again" })).toBeEnabled();
  }, 30_000);

  it("plays a captured frame before and after, with red boxes at the screenshot's scale, and text frames' changed lines boxed", async () => {
    await renderReview([captured]);
    expect(line()).toHaveTextContent(`${NAME}The badge turns red and the count goes up. 2 frames.`);
    fireEvent.click(within(line()!).getByRole("button", { name: "Play the change" }));
    const view = await screen.findByRole("region", { name: NAME }, SLOW);
    await waitFor(() => expect(document.activeElement).toBe(within(view).getByRole("heading", { name: NAME })));
    const player = within(view).getByRole("group", { name: "Player" });

    // It starts on Before, and a pressed side holds.
    fireEvent.click(within(player).getByRole("button", { name: "Before" }));
    expect(await within(view).findByRole("img", { name: "Badge, before" }, SLOW)).toHaveAttribute("src", PNG);
    const box = view.querySelector<HTMLElement>(".capture-region")!;
    expect(box.dataset.box).toBe("8,6,8,12");
    expect(box.style.left).toBe("20%");
    expect(box.style.top).toBe("20%");
    expect(box.style.width).toBe("20%");
    expect(box.style.height).toBe("40%");
    fireEvent.click(within(player).getByRole("button", { name: "After" }));
    expect(await within(view).findByRole("img", { name: "Badge, after" })).toBeInTheDocument();
    fireEvent.click(within(player).getByRole("checkbox", { name: "Red boxes on what differs" }));
    await waitFor(() => expect(view.querySelector(".capture-region")).toBeNull());
    fireEvent.click(within(player).getByRole("checkbox", { name: "Red boxes on what differs" }));
    expect(within(view).getByText("chrome --window-size=40,30 /badge")).toBeInTheDocument();

    // j steps to the text frame; its changed lines, and only those, are boxed.
    press("j");
    await waitFor(() => expect(view.querySelectorAll('[data-changed="true"]')).toHaveLength(1), SLOW);
    expect([...view.querySelectorAll(".capture-lines")].map((piece) => [piece.textContent, piece.hasAttribute("data-changed")])).toEqual([
      ["name: badge", false],
      ["count: 4\nunit: items", true],
    ]);
    fireEvent.click(within(player).getByRole("button", { name: "Before" }));
    await waitFor(() => expect(view.querySelector('[data-changed="true"]')).toHaveTextContent("count: 3"), SLOW);
    press("Escape");
    await waitFor(() => expect(screen.queryByRole("region", { name: NAME })).toBeNull());
  }, 30_000);

  it("switches between before and after on its own while it plays, and Pause holds a side", async () => {
    await renderReview([captured]);
    fireEvent.click(within(line()!).getByRole("button", { name: "Play the change" }));
    const view = await screen.findByRole("region", { name: NAME }, SLOW);
    const said = () => getStatus(view).textContent;
    expect(said()).toBe("Before · frame 1 of 2");
    await waitFor(() => expect(said()).toBe("After · frame 1 of 2"), { timeout: SIDE_MS * 3 });
    fireEvent.click(within(view).getByRole("button", { name: "Pause" }));
    const held = said();
    await new Promise((resolve) => setTimeout(resolve, SIDE_MS * 1.5));
    expect(said()).toBe(held);
  }, 30_000);
});
