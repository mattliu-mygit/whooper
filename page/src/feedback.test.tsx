import { fireEvent as dom, screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";
import { createFeedback, FeedbackLine, FEEDBACK_SLOW_MS } from "solid-ditto";
import { HOLD_MS } from "./store";
import { renderWithFakeHost } from "./test/connect";
import { render } from "./test/render";

// What the page says the moment an action is pressed, while its call runs, and once it returns, with
// the fake host holding the call until the test lets it go.

const click = (element: Element) => (dom.click(element), flush());

const RUN = "20310727T010246Z-101";
const TITLE = "refactor(cache): separate the cache configuration";

/** A call the fake host holds until `open`. */
function gate() {
  let open!: () => void;
  const promise = new Promise<void>((resolve) => (open = resolve));
  return { promise, open };
}

/** Waits for the line to say text, past the pending words. */
const said = (text: string | RegExp) => waitFor(() => expect(screen.getByRole("status")).toHaveTextContent(text));

describe("instant feedback on actions", () => {
  afterEach(() => vi.useRealTimers());

  it("replaces the pending words with how far a call got, keeping still working, and does nothing once it ended", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    let feedback!: ReturnType<typeof createFeedback>;
    render(() => {
      feedback = createFeedback();
      return <FeedbackLine line={feedback.line()} held={false} />;
    });
    let finish!: () => void;
    const ran = feedback.run("Removing 82 reviews…", () => new Promise((resolve) => (finish = () => resolve({ text: "Removed 82 reviews." }))));
    flush();
    feedback.progress("Removing 82 reviews… 32 of 82 done");
    flush();
    expect(screen.getByRole("status")).toHaveTextContent(/^Removing 82 reviews… 32 of 82 done$/);
    // One status, never marked busy, so screen readers announce "still working" as it comes.
    const pending = screen.getByRole("status");
    expect(pending).not.toHaveAttribute("aria-busy");
    vi.advanceTimersByTime(FEEDBACK_SLOW_MS);
    flush();
    expect(screen.getByRole("status")).toHaveTextContent(/^Removing 82 reviews… 32 of 82 done still working$/);
    expect(screen.getByRole("status")).toBe(pending);
    feedback.progress("Removing 82 reviews… 64 of 82 done");
    flush();
    expect(screen.getByRole("status")).toHaveTextContent(/^Removing 82 reviews… 64 of 82 done still working$/);
    finish();
    await ran;
    feedback.progress("Removing 82 reviews… 82 of 82 done");
    flush();
    expect(screen.getByRole("status")).toHaveTextContent(/^Removed 82 reviews\.$/);
  });

  it("says at once that a row's rerun is starting, marks the row, holds the actions, and then says it started", async () => {
    const held = gate();
    const host = renderWithFakeHost({
      openOnReady: "/",
      wait: (action) => (action === "rerun" ? held.promise : undefined),
      userStart: { start: "started" },
    });
    const ready = await screen.findByRole("list", { name: "Ready to approve" });
    click(screen.getByRole("button", { name: `Actions for ${TITLE}` }));
    click(await screen.findByRole("menuitem", { name: "Rerun" }));

    // Before the host answers: the line, the row's detail, and the other actions held. (The menu hands
    // its choice over after it closes; the bar and header tests below check the line in the click's turn.)
    expect(await screen.findByRole("status")).toHaveTextContent(`Starting a rerun of “${TITLE}”…`);
    expect(ready.querySelector(`[data-row="${RUN}"] .w-row-detail`)).toHaveTextContent(/ · starting rerun…$/);
    click(screen.getByRole("button", { name: `Actions for ${TITLE}` }));
    expect(await screen.findByRole("menuitem", { name: "Park" })).toHaveAttribute("data-disabled");

    held.open();
    await said(`Started a rerun of “${TITLE}”.`);
    // The line says what it did once the lists are read again, so the row says the rerun starts, in Reviewing.
    const reviewing = screen.getByRole("list", { name: "Reviewing" });
    expect(reviewing.querySelector(`[data-row="${RUN}"] .w-row-detail`)).toHaveTextContent(/^widgets#101 · @alex · Rerun starting… · Jul 26, 2031$/);
    expect(ready.querySelector(`[data-row="${RUN}"]`)).toBeNull();
    expect(host.calls("rerun")).toEqual([[RUN]]);
  });

  it("sends one call for a double click on the selection bar, says how many it starts, then that they wait for slots", async () => {
    const held = gate();
    const host = renderWithFakeHost({ openOnReady: "/", wait: (action) => (action === "rerun" ? held.promise : undefined) });
    const sections = await waitFor(() => {
      const found = document.querySelector<HTMLElement>(".w-sections");
      expect(found).not.toBeNull();
      return found!;
    });
    const boxes = [...sections.querySelectorAll<HTMLInputElement>(".w-row-check:not(:disabled)")].slice(0, 2);
    for (const box of boxes) click(box);
    const rerun = within(screen.getByRole("region", { name: "Selected reviews" })).getByRole("button", { name: /^Rerun/ });

    // Two clicks before Solid draws the first one's disabled button.
    dom.click(rerun);
    dom.click(rerun);
    flush();
    expect(screen.getByRole("status")).toHaveTextContent("Starting 2 reruns…");
    expect(rerun).toBeDisabled();
    expect(sections.querySelectorAll(".w-row-detail")[0]).toHaveTextContent("starting rerun…");

    held.open();
    await said("Queued 2 reruns; they start as slots free.");
    expect(host.calls("rerun")).toHaveLength(1);
  });

  it("moves failed and waiting rows to Reviewing as queued reruns, without their old cause or the pending words, and keeps the failure as the previous attempt", async () => {
    const FAILED = "20310727T005510Z-109";
    const WAITING = "20310727T013000Z-115";
    const held = gate();
    const reads = gate();
    let holdReads = false;
    renderWithFakeHost({
      openOnReady: "/",
      wait: (action) => (action === "rerun" ? held.promise : action === "reviews" && holdReads ? reads.promise : undefined),
      userStart: { start: "waits", ahead: 2 },
    });
    const detail = (id: string) => document.querySelector(`[data-row="${id}"] .w-row-detail`);
    const sectionOf = (id: string) => document.querySelector(`[data-row="${id}"]`)?.closest("section")?.getAttribute("data-section");
    await waitFor(() => expect(detail(FAILED)).not.toBeNull());
    expect(detail(FAILED)).toHaveTextContent(/^gadgets#109 · @riley · The review agent left no usable findings · Jul 26, 2031$/);
    expect(detail(WAITING)).toHaveTextContent(/^widgets#115 · waiting · Docker isn't running · Jul 26, 2031$/);
    expect([sectionOf(FAILED), sectionOf(WAITING)]).toEqual(["failed", "waiting"]);
    for (const id of [FAILED, WAITING]) click(document.querySelector<HTMLInputElement>(`[data-row="${id}"] .w-row-check`)!);
    click(within(screen.getByRole("region", { name: "Selected reviews" })).getByRole("button", { name: "Rerun all 2" }));

    // While the call runs, the rows keep what they said and add the pending words.
    expect(screen.getByRole("status")).toHaveTextContent("Starting 2 reruns…");
    expect(detail(FAILED)).toHaveTextContent(/^gadgets#109 · @riley · The review agent left no usable findings · Jul 26, 2031 · starting rerun…$/);
    expect(detail(WAITING)).toHaveTextContent(/ · starting rerun…$/);

    // The rerun returns, and the lists' read after it waits: the rows still say the pending words,
    // never the old failure alone.
    holdReads = true;
    held.open();
    await new Promise((resolve) => setTimeout(resolve, 20));
    flush();
    expect(screen.getByRole("status")).toHaveTextContent("Starting 2 reruns…");
    expect(detail(FAILED)).toHaveTextContent(/ · starting rerun…$/);
    reads.open();
    await said("Queued 2 reruns; they start as slots free.");
    expect(detail(FAILED)).toHaveTextContent(/^gadgets#109 · @riley · Rerun queued · 2 ahead · Jul 26, 2031$/);
    expect(detail(WAITING)).toHaveTextContent(/^widgets#115 · Rerun queued · 2 ahead · Jul 26, 2031$/);
    expect([sectionOf(FAILED), sectionOf(WAITING)]).toEqual(["reviewing", "reviewing"]);
    expect(document.querySelector(".w-sections")).not.toHaveTextContent("starting rerun…");
    expect(document.querySelector('[data-section="failed"]')).toBeNull();

    // Opened, the review shows the failure as the previous attempt, under the queued rerun.
    click(document.querySelector<HTMLButtonElement>(`[data-row="${FAILED}"] .w-row-open`)!);
    const heading = await screen.findByRole("heading", { name: /Previous attempt · Review failed/ });
    const card = heading.closest("section")!;
    expect(card).toHaveTextContent("Rerun queued · 2 ahead");
    expect(within(card).getByLabelText("Why it failed")).toHaveTextContent("the review run exited 0 without findings");
  });

  it("says a rerun queued while Whooper is paused waits for Resume, on the line and the row", async () => {
    renderWithFakeHost({ openOnReady: "/" });
    const pause = await screen.findByRole("button", { name: "Pause" });
    await waitFor(() => expect(pause).toBeEnabled());
    click(pause);
    expect(await screen.findByRole("button", { name: "Resume" })).toBeInTheDocument();
    // The pause holds the actions briefly after it.
    await new Promise((resolve) => setTimeout(resolve, HOLD_MS + 100));
    click(screen.getByRole("button", { name: `Actions for ${TITLE}` }));
    click(await screen.findByRole("menuitem", { name: "Rerun" }));
    // The header's line still says it paused; the list's line says the rerun.
    expect(await screen.findByText(`Queued a rerun of “${TITLE}”; Whooper is paused, and Resume starts it.`)).toBeInTheDocument();
    const reviewing = screen.getByRole("list", { name: "Reviewing" });
    expect(reviewing.querySelector(`[data-row="${RUN}"] .w-row-detail`)).toHaveTextContent(/^widgets#101 · @alex · Rerun queued · Whooper is paused · Jul 26, 2031$/);
  });

  it("says a header action at once, holds its button, and replaces the words with the failure, Failed: in red", async () => {
    const held = gate();
    const host = renderWithFakeHost({
      openOnReady: `/reviews/${RUN}`,
      wait: (action) => (action === "park" ? held.promise : undefined),
      refuse: (action) => (action === "park" ? "whooper-park: the review's state folder is read-only" : null),
    });
    const skip = await waitFor(() => {
      const button = screen.getByRole("button", { name: "Park" });
      expect(button).toBeEnabled();
      return button;
    });
    dom.click(skip);
    dom.click(skip);
    flush();
    expect(screen.getByRole("status")).toHaveTextContent("Parking this pull request…");
    expect(skip).toBeDisabled();
    expect(screen.getByRole("button", { name: "Rerun review" })).toBeDisabled();

    held.open();
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("Failed: whooper-park: the review's state folder is read-only");
    expect(alert.closest("[data-failed]")?.querySelector("strong")).toHaveTextContent(/^Failed:$/);
    expect(screen.queryByText("Parking this pull request…")).not.toBeInTheDocument();
    expect(host.calls("park")).toEqual([[RUN]]);
  });

  it("says Pause at once and then that it paused", async () => {
    const held = gate();
    renderWithFakeHost({ openOnReady: "/", wait: (action) => (action === "pause" ? held.promise : undefined) });
    const pause = await waitFor(() => {
      const button = screen.getByRole("button", { name: "Pause" });
      expect(button).toBeEnabled();
      return button;
    });
    click(pause);
    expect(screen.getByRole("status")).toHaveTextContent("Pausing the scheduled rounds…");
    expect(pause).toBeDisabled();
    held.open();
    await said("Paused the scheduled rounds.");
  });

  it("adds still working once a call runs 10 seconds, and refuses a second call meanwhile", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    let feedback!: ReturnType<typeof createFeedback>;
    render(() => {
      feedback = createFeedback();
      return <FeedbackLine line={feedback.line()} held={false} />;
    });
    const held = gate();
    const first = feedback.run("Queuing 4 reruns…", async () => (await held.promise, { text: "Queued 4 reruns." }));
    flush();
    expect(screen.getByRole("status")).toHaveTextContent(/^Queuing 4 reruns…$/);
    vi.advanceTimersByTime(FEEDBACK_SLOW_MS - 1);
    flush();
    expect(screen.getByRole("status")).toHaveTextContent(/^Queuing 4 reruns…$/);
    vi.advanceTimersByTime(1);
    flush();
    expect(screen.getByRole("status")).toHaveTextContent(/^Queuing 4 reruns… still working$/);

    expect(await feedback.run("Queuing 4 reruns…", async () => ({ text: "sent twice" }))).toBe(false);
    held.open();
    expect(await first).toBe(true);
    flush();
    expect(screen.getByRole("status")).toHaveTextContent(/^Queued 4 reruns\.$/);
  });
});
