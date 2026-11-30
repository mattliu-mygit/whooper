import { screen, waitFor, within } from "@testing-library/dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { longFlow, RETRY_RUN, retryOverview } from "../fixtures";
import { usePageCss } from "../test/layout";
import { fireEvent, openReview, SLOW, walkthrough } from "../test/review";
import { CHARACTER, cut, fitCall, LANE_MAX, LANE_MIN, wrapName } from "./FlowDiagram";

// Long participant names once ran past their boxes into the next ones, and long calls were cut with
// no way to read them whole. jsdom measures no text, so these check the sizes FlowDiagram gives each
// box from its text's length, that nothing cut is out of reach of a click, and the rules that keep a
// wide diagram scrolling in its own box.
describe("wrapping and cutting names and calls", () => {
  it("breaks a long name at a dot or between camelCase words, and cuts its second line", () => {
    expect(wrapName("ConversationRowActions", 22)).toEqual({ lines: ["ConversationRowActions"], cut: false });
    expect(wrapName("datasetImports.run mutation", 20)).toEqual({ lines: ["datasetImports.run", "mutation"], cut: false });
    expect(wrapName("DatasetImportProgressSubscriptionManagerWithRetries", 22)).toEqual({ lines: ["DatasetImportProgress", "SubscriptionManagerWi…"], cut: true });
    // One piece longer than a line breaks inside it.
    expect(wrapName("abcdefghijklmnopqrstuvwxyz", 10).lines).toEqual(["abcdefghij", "klmnopqrs…"]);
    expect(cut("openImport(conversationImportId)", 12)).toBe("openImport(…");
  });

  it("keeps a call whole when it fits, and cuts the old and new labels of a changed call to share the room", () => {
    const call = { label: "mutateAsync({ datasetId, conversationImportId })", old_label: "mutate({ datasetId })", status: "changed" as const };
    expect(fitCall(call, 1000)).toEqual({ old: call.old_label, label: call.label, cut: false });
    const fit = fitCall(call, 30 * CHARACTER);
    expect(fit.cut).toBe(true);
    expect(fit.old!.length + 3 + fit.label.length + " changed".length).toBeLessThanOrEqual(30);
    expect(fit.label.endsWith("…")).toBe(true);
  });
});

describe("the calls before and after with long names", () => {
  let removeCss: () => void;
  beforeEach(() => {
    removeCss = usePageCss();
  });
  afterEach(() => removeCss());

  const render = async () => {
    Element.prototype.scrollIntoView = vi.fn();
    openReview(RETRY_RUN, { overview: { ...retryOverview(), flow: longFlow() } });
    await walkthrough();
    return screen.findByRole("group", { name: "Importing a conversation into a dataset: calls before and after this change" }, SLOW);
  };
  afterEach(() => {
    // @ts-expect-error jsdom has no scrollIntoView; the test put one in for itself.
    delete Element.prototype.scrollIntoView;
  });

  it("sizes each lane to its name, within bounds, with every line inside its box and no box over the next", async () => {
    const svg = await render();
    const boxes = [...svg.querySelectorAll(".flow-actor")].map((actor) => {
      const rect = actor.querySelector("rect")!;
      const x = Number(rect.getAttribute("x"));
      const width = Number(rect.getAttribute("width"));
      expect(width + 8).toBeGreaterThanOrEqual(LANE_MIN);
      expect(width + 8).toBeLessThanOrEqual(LANE_MAX);
      const lines = [...actor.querySelectorAll("tspan")];
      expect(lines.length).toBeLessThanOrEqual(2);
      for (const line of lines) expect(line.textContent!.length * CHARACTER, line.textContent!).toBeLessThanOrEqual(width - 16);
      return { x, width };
    });
    expect(boxes).toHaveLength(5);
    for (let i = 1; i < boxes.length; i++) expect(boxes[i].x).toBeGreaterThanOrEqual(boxes[i - 1].x + boxes[i - 1].width);
    expect([...svg.querySelectorAll(".flow-actor text")].map((text) => text.textContent)).toEqual([
      "ConversationRowActions",
      "DatasetImportProvider",
      "datasetImports.runmutation",
      "createDatasetImport run",
      "DatasetImportProgressSubscriptionManagerWit…",
    ]);
  }, 30_000);

  it("keeps each call's label inside the diagram", async () => {
    const svg = await render();
    const width = Number(svg.getAttribute("width"));
    for (const text of svg.querySelectorAll<SVGTextElement>(".flow-call text")) {
      const length = text.textContent!.length * CHARACTER;
      const x = Number(text.getAttribute("x"));
      const [left, right] = text.getAttribute("text-anchor") === "start" ? [x, x + length] : [x - length / 2, x + length / 2];
      expect(left, text.textContent!).toBeGreaterThanOrEqual(0);
      expect(right, text.textContent!).toBeLessThanOrEqual(width);
    }
  }, 30_000);

  it("shows a cut name whole on a click or Enter, with no hover title", async () => {
    const svg = await render();
    expect(svg.querySelector("title")).toBeNull();
    const name = within(svg).getByRole("button", { name: "Participant: DatasetImportProgressSubscriptionManagerWithRetries" });
    fireEvent.keyDown(name, { key: "Enter" });
    expect(document.querySelector(".flow-shown")).toHaveTextContent("Participant: DatasetImportProgressSubscriptionManagerWithRetries");
    // A name shown whole in its box is no button.
    expect(within(svg).queryByRole("button", { name: "Participant: ConversationRowActions" })).toBeNull();
  }, 30_000);

  it("shows a cut call whole under the diagram and under the line it opens", async () => {
    const svg = await render();
    const whole = "DatasetImportProvider to datasetImports.run mutation: mutate({ datasetId }), now mutateAsync({ datasetId, conversationImportId, overwriteExistingRows }), changed";
    const call = within(svg).getByRole("button", { name: whole });
    expect(call).toHaveAttribute("data-cut");
    fireEvent.click(call);
    expect(document.querySelector(".flow-shown")).toHaveTextContent(`${whole} (src/retry.rs:7)`);
    await waitFor(() => expect(document.querySelector(".call-card")).toHaveTextContent(`Call: ${whole}`), SLOW);
    // A call with no lines is still a button, to read it whole.
    fireEvent.click(within(svg).getByRole("button", { name: /^createDatasetImport run to DatasetImportProgress/ }));
    expect(document.querySelector(".flow-shown")).toHaveTextContent("createDatasetImport run to DatasetImportProgressSubscriptionManagerWithRetries: subscribeToProgress(runId), removed");
  }, 30_000);

  it("scrolls a wide diagram in its own box instead of widening the column", async () => {
    const svg = await render();
    const flow = svg.closest(".flow")!;
    const canvas = svg.closest(".flow-canvas")!;
    expect(getComputedStyle(flow).gridTemplateColumns).toBe("minmax(0, 1fr)");
    expect(getComputedStyle(flow).getPropertyValue("min-inline-size")).toBe("0px");
    expect(getComputedStyle(canvas).overflowX).toBe("auto");
    expect(getComputedStyle(canvas).getPropertyValue("min-inline-size")).toBe("0px");
    expect(getComputedStyle(svg).getPropertyValue("max-inline-size")).toBe("none");
    // Names and lifelines are in one drawing, so they scroll together.
    expect(svg.querySelectorAll(".flow-actor line")).toHaveLength(5);
    expect(getComputedStyle(document.querySelector(".flow-shown")!).getPropertyValue("overflow-wrap")).toBe("anywhere");
  }, 30_000);
});
