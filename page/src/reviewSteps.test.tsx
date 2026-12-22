import { fireEvent, screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ActivityStep } from "./protocol";
import { renderWithFakeHost } from "./test/connect";

// A running or failed review's steps, as a CI job's log lists them (activity.jsonl, src/activity.rs):
// each with its status, its time, and what it found, and a disclosure with its lines; the running
// step opens on its own, and what the user opened or closed stays so while the page reads again.

const RUNNING = "20310727T014000Z-120";
const FAILED = "20310727T005510Z-109";
/** In seconds, as activity.jsonl's times are. */
const NOW = Date.parse("2031-07-27T02:00:00Z") / 1000;

function step(name: string, label: string, fields: Partial<ActivityStep> = {}): ActivityStep {
  return { step: name, label, status: "done", started_at: NOW - 600, ended_at: NOW - 480, summary: null, lines: [], ...fields };
}

const STEPS: ActivityStep[] = [
  step("fetch", "Fetching", { ended_at: NOW - 590 }),
  step("setup", "Setup", { started_at: NOW - 590, ended_at: NOW - 470 }),
  step("test-gaps", "Test gaps", { started_at: NOW - 470, ended_at: NOW - 400, summary: "12 of 40 changed lines untested" }),
  step("agent", "Agent", {
    status: "running",
    started_at: NOW - 400,
    ended_at: null,
    lines: [
      { at: NOW - 390, line: "Reading diff.patch" },
      { at: NOW - 380, line: "<b>Searching</b> for readConfig in head" },
    ],
  }),
  step("mutation", "Mutation", { status: "skipped", started_at: null, ended_at: null, summary: "[review] skip leaves it out" }),
];

const row = (label: string) => screen.getAllByRole("button").find((button) => button.textContent?.trim().startsWith(label))!;
const log = (label: string) => document.getElementById(row(label).getAttribute("aria-controls")!)!;

describe("a review's steps", () => {
  beforeEach(() => {
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(NOW * 1000);
  });
  afterEach(() => vi.useRealTimers());

  it("lists each step with its status, its time, and what it found, the running one open", async () => {
    renderWithFakeHost({ openOnReady: `/reviews/${RUNNING}`, shown: { [RUNNING]: { activity: STEPS, setup_tail: "Go: downloaded head's modules." } } });
    const list = await screen.findByRole("list", { name: "Steps" });
    expect(within(list).getAllByRole("listitem")).toHaveLength(5);
    expect(row("Setup")).toHaveTextContent("Setup · 2 min");
    expect(within(row("Setup")).getByLabelText("Done")).toBeInTheDocument();
    expect(row("Test gaps")).toHaveTextContent("Test gaps · 1 min · 12 of 40 changed lines untested");
    expect(row("Agent")).toHaveTextContent("Agent · 6 min");
    expect(within(row("Agent")).getByLabelText("Running")).toBeInTheDocument();
    expect(row("Mutation")).toHaveTextContent("Mutation · [review] skip leaves it out");
    expect(within(row("Mutation")).getByLabelText("Skipped")).toBeInTheDocument();
    // The running step opens by itself; the rest are closed.
    expect(row("Agent")).toHaveAttribute("aria-expanded", "true");
    expect(row("Fetching")).toHaveAttribute("aria-expanded", "false");
    expect(log("Fetching")).not.toBeVisible();
    // A line is text, never HTML.
    expect(log("Agent")).toHaveTextContent("<b>Searching</b> for readConfig in head");
    expect(log("Agent").querySelector("b")).toBeNull();
    // Setup's log is the end of setup.log.
    fireEvent.click(row("Setup"));
    flush();
    expect(log("Setup")).toBeVisible();
    expect(log("Setup")).toHaveTextContent("Go: downloaded head's modules.");
  });

  it("keeps a step the user closed closed when the steps are read again, and its log at the bottom", async () => {
    const host = renderWithFakeHost({ openOnReady: `/reviews/${RUNNING}`, shown: { [RUNNING]: { activity: STEPS, setup_tail: null } } });
    await screen.findByRole("list", { name: "Steps" });
    const box = log("Agent");
    // jsdom lays nothing out, so the box says its own size.
    Object.defineProperty(box, "clientHeight", { configurable: true, value: 100 });
    let height = 400;
    Object.defineProperty(box, "scrollHeight", { configurable: true, get: () => height });
    const more = (n: number) => [...STEPS.slice(0, 3), { ...STEPS[3], lines: [...STEPS[3].lines, ...Array.from({ length: n }, (_, i) => ({ at: NOW, line: `Running go test ${i}` }))] }, STEPS[4]];
    // At the bottom, new lines keep it there.
    box.scrollTop = 300;
    fireEvent.scroll(box);
    height = 500;
    host.stepReview(RUNNING, more(1));
    await waitFor(() => expect(box).toHaveTextContent("Running go test 0"));
    expect(box.scrollTop).toBe(500);
    // Scrolled up, it stays where the user left it.
    box.scrollTop = 50;
    fireEvent.scroll(box);
    height = 600;
    host.stepReview(RUNNING, more(2));
    await waitFor(() => expect(box).toHaveTextContent("Running go test 1"));
    expect(box.scrollTop).toBe(50);
    // Closed, it stays closed after another read; one the user opened stays open.
    fireEvent.click(row("Agent"));
    fireEvent.click(row("Fetching"));
    flush();
    host.stepReview(RUNNING, more(3));
    await waitFor(() => expect(log("Agent")).toHaveTextContent("Running go test 2"));
    expect(row("Agent")).toHaveAttribute("aria-expanded", "false");
    expect(row("Fetching")).toHaveAttribute("aria-expanded", "true");
    expect(host.calls("show-review")).toContainEqual([RUNNING, "--activity"]);
  });

  it("shows the steps on a failed review's card", async () => {
    const failed = [step("fetch", "Fetching"), step("agent", "Agent", { status: "failed", summary: "the review run exited 0 without findings" })];
    renderWithFakeHost({ openOnReady: `/reviews/${FAILED}`, shown: { [FAILED]: { activity: failed } } });
    await screen.findByRole("heading", { name: "Review failed" });
    expect(within(row("Agent")).getByLabelText("Failed")).toBeInTheDocument();
    expect(row("Agent")).toHaveTextContent("Agent · 2 min · the review run exited 0 without findings");
  });
});
