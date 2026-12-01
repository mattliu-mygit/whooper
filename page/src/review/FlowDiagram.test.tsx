import { screen, waitFor, within } from "@testing-library/dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { longFlow, RETRY_RUN, retryOverview, wrapFlow } from "../fixtures";
import { usePageCss } from "../test/layout";
import { fireEvent, openReview, SLOW, walkthrough } from "../test/review";
import { CHARACTER, cut, LANE_MAX, LANE_MIN, lineLength, wrapCall, wrapName, wrapText } from "./FlowDiagram";

// Long participant names once ran past their boxes into the next ones, and long calls were cut with
// no way to read them whole, then cut with … at the diagram's edges. jsdom measures no text, so these
// check the sizes FlowDiagram gives each box and line from its text's length, that no call's label is
// cut, that a cut name is in reach of a click, and the rules that keep a wide diagram scrolling in
// its own box.
describe("wrapping and cutting names and calls", () => {
  it("breaks a long name at a dot or between camelCase words, and cuts its second line", () => {
    expect(wrapName("ConversationRowActions", 22)).toEqual({ lines: ["ConversationRowActions"], cut: false });
    expect(wrapName("datasetImports.run mutation", 20)).toEqual({ lines: ["datasetImports.run", "mutation"], cut: false });
    expect(wrapName("DatasetImportProgressSubscriptionManagerWithRetries", 22)).toEqual({ lines: ["DatasetImportProgress", "SubscriptionManagerWi…"], cut: true });
    // One piece longer than a line breaks inside it.
    expect(wrapName("abcdefghijklmnopqrstuvwxyz", 10).lines).toEqual(["abcdefghij", "klmnopqrs…"]);
    expect(cut("openImport(conversationImportId)", 12)).toBe("openImport(…");
  });

  it("wraps text at spaces, breaks a word longer than a line, and drops no character", () => {
    expect(wrapText("start one PostgreSQL container for each test package", 20)).toEqual(["start one PostgreSQL", "container for each", "test package"]);
    expect(wrapText("ok", 20)).toEqual(["ok"]);
    // A word longer than a line breaks where a name may, or at the line's end when no piece fits.
    expect(wrapText("createTableStatementWithPrimaryKeyEngine(table)", 20)).toEqual(["createTableStatement", "WithPrimaryKey", "Engine(table)"]);
    expect(wrapText("abcdefghijklmnopqrstuvwxyz", 10)).toEqual(["abcdefghij", "klmnopqrst", "uvwxyz"]);
    const text = "SHOW CREATE TABLE for each table the migration touched, compared column by column";
    for (const max of [4, 9, 17, 30, 200]) {
      const lines = wrapText(text, max);
      for (const line of lines) expect(line.length, line).toBeLessThanOrEqual(max);
      expect(lines.join("").replaceAll(" ", "")).toBe(text.replaceAll(" ", ""));
      // Broken only at spaces when every word fits on a line.
      if (max >= "migration".length) expect(lines.join(" ")).toBe(text);
    }
  });

  it("gives a changed call's old label and new one lines of their own, never cut, with its word after the last", () => {
    const call = { label: "mutateAsync({ datasetId, conversationImportId })", old_label: "mutate({ datasetId })", status: "changed" as const };
    const text = (lines: ReturnType<typeof wrapCall>) => lines.map((line) => line.map((part) => part.text).join(""));
    expect(text(wrapCall(call, 1000))).toEqual(["mutate({ datasetId })", "→ mutateAsync({ datasetId, conversationImportId }) changed"]);
    expect(wrapCall(call, 1000)[0]).toEqual([{ kind: "old", text: "mutate({ datasetId })" }]);
    expect(wrapCall(call, 1000)[1].map((part) => part.kind)).toEqual(["to", "label", "tag"]);
    const narrow = wrapCall(call, 22 * CHARACTER);
    expect(text(narrow)).toEqual(["mutate({ datasetId })", "→ mutateAsync({", "datasetId,", "conversationImportId", "}) changed"]);
    for (const line of narrow) expect(lineLength(line)).toBeLessThanOrEqual(22);
    expect(narrow.flat().filter((part) => part.kind === "old").map((part) => part.text)).toEqual(["mutate({ datasetId })"]);
    expect(text(narrow).join("")).not.toContain("…");
    // The word joins the last line when it fits there.
    expect(text(wrapCall({ label: "retry", old_label: null, status: "added" }, 1000))).toEqual(["retry new"]);
    expect(text(wrapCall({ label: "retry", old_label: null, status: "same" }, 1000))).toEqual(["retry"]);
  });
});

/** Each call's label as drawn: one string per line. */
function drawnLines(call: Element): string[] {
  return [...call.querySelectorAll(".flow-line")].map((line) => line.textContent!);
}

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

  it("keeps each line of each call's label inside the diagram, and cuts none", async () => {
    const svg = await render();
    const width = Number(svg.getAttribute("width"));
    for (const text of svg.querySelectorAll<SVGTextElement>(".flow-call text")) {
      const x = Number(text.getAttribute("x"));
      expect(text.textContent).not.toContain("…");
      for (const line of text.querySelectorAll(".flow-line")) {
        const length = line.textContent!.length * CHARACTER;
        const [left, right] = text.getAttribute("text-anchor") === "start" ? [x, x + length] : [x - length / 2, x + length / 2];
        expect(left, line.textContent!).toBeGreaterThanOrEqual(0);
        expect(right, line.textContent!).toBeLessThanOrEqual(width);
      }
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

  it("shows a call whole under the diagram and under the line it opens", async () => {
    const svg = await render();
    const whole = "DatasetImportProvider to datasetImports.run mutation: mutate({ datasetId }), now mutateAsync({ datasetId, conversationImportId, overwriteExistingRows }), changed";
    const call = within(svg).getByRole("button", { name: whole });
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

describe("the calls before and after with labels that wrap", () => {
  let removeCss: () => void;
  beforeEach(() => {
    removeCss = usePageCss();
    Element.prototype.scrollIntoView = vi.fn();
  });
  afterEach(() => {
    removeCss();
    // @ts-expect-error jsdom has no scrollIntoView; the test put one in for itself.
    delete Element.prototype.scrollIntoView;
  });

  const render = async () => {
    openReview(RETRY_RUN, { overview: { ...retryOverview(), flow: wrapFlow() } });
    await walkthrough();
    const svg = await screen.findByRole("group", { name: "Running the migration tests: calls before and after this change" }, SLOW);
    return { svg, calls: [...svg.querySelectorAll(".flow-call")] };
  };

  it("wraps each label onto as many lines as it needs, keeping every word, in the room right of its arrow's start", async () => {
    const { svg, calls } = await render();
    const width = Number(svg.getAttribute("width"));
    const flow = wrapFlow();
    expect(calls.map((call) => Number(call.getAttribute("data-lines")))).toEqual([3, 2, 3, 3, 2, 1]);
    calls.forEach((call, index) => {
      const lines = drawnLines(call);
      expect(lines).toHaveLength(Number(call.getAttribute("data-lines")));
      // Every character of the old label, the new one, and the word is drawn, in order.
      const { label, old_label, status } = flow.calls[index];
      const word = { same: "", added: "new", removed: "removed", changed: "changed" }[status];
      expect(lines.join("").replace(/[\s→]/g, "")).toBe([old_label, label, word].join("").replace(/\s/g, ""));
      expect(lines.join("")).not.toContain("…");
      const text = call.querySelector("text")!;
      const x = Number(text.getAttribute("x"));
      for (const line of lines) {
        const length = line.length * CHARACTER;
        if (text.getAttribute("text-anchor") === "middle") expect(x + length / 2, line).toBeLessThanOrEqual(width);
        else expect(x + length, line).toBeLessThanOrEqual(width);
      }
    });
  }, 30_000);

  it("draws a changed call's old label struck on its own line and the new one from the next", async () => {
    const { calls } = await render();
    const changed = calls[2];
    expect(drawnLines(changed)).toEqual(["SHOW CREATE TABLE for every table in the database", "→ SHOW CREATE TABLE for each table the migration touched,", "compared column by column changed"]);
    const lines = [...changed.querySelectorAll(".flow-line")];
    const firstNew = lines.findIndex((line) => line.querySelector(".flow-label"));
    expect(firstNew).toBeGreaterThan(0);
    for (const line of lines.slice(0, firstNew)) expect(line.querySelector(".flow-label, .flow-tag")).toBeNull();
    for (const line of lines.slice(firstNew)) expect(line.querySelector(".flow-old")).toBeNull();
    expect(lines[firstNew].textContent!.startsWith("→ ")).toBe(true);
    // The word follows the last line.
    expect(lines.at(-1)!.querySelector(".flow-tag")).toHaveTextContent("changed");
  }, 30_000);

  it("grows each row for its lines, with the label above its arrow and no row over the next", async () => {
    const { calls } = await render();
    let bottom = -Infinity;
    for (const call of calls) {
      const hit = call.querySelector(".flow-hit")!;
      const top = Number(hit.getAttribute("y"));
      const height = Number(hit.getAttribute("height"));
      expect(top, drawnLines(call)[0]).toBeGreaterThanOrEqual(bottom);
      bottom = top + height;
      const lines = Number(call.getAttribute("data-lines"));
      const text = call.querySelector("text")!;
      const first = Number(text.getAttribute("y"));
      const last = first + (lines - 1) * 15;
      const self = call.querySelector("path");
      const arrow = self ? Number(self.getAttribute("d")!.match(/^M[\d.]+,([\d.]+)/)![1]) + 6 : Number(call.querySelector("line")!.getAttribute("y1"));
      // A label's lines are over its arrow, or beside a call to itself from its loop down.
      if (self) expect(first).toBeLessThanOrEqual(arrow + 6);
      else expect(last).toBeLessThan(arrow);
      expect(arrow).toBeGreaterThan(top);
      expect(Math.max(arrow + 6, last + 4)).toBeLessThanOrEqual(bottom);
    }
  }, 30_000);
});
