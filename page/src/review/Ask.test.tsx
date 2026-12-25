import { fireEvent as dom, screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";
import { FEEDBACK_SLOW_MS } from "solid-ditto";
import { NAME_RUN, reviewRecords } from "../fixtures";
import type { AskChat } from "../protocol";
import { ASK_WIDTH, askWidth } from "./askWidth";
import { chatName } from "./Ask";
import { usePageCss } from "../test/layout";
import { fireEvent, openReview, press, SLOW, walkthrough } from "../test/review";
import { getStatus } from "../test/status";

const RUN = NAME_RUN;
const WHAT = "Description";

function gate() {
  let open!: () => void;
  const promise = new Promise<void>((resolve) => (open = resolve));
  return { promise, open };
}

/** Selects the text of `node` from `start` to `end`, as a drag does, and lets the mouse go over it. */
async function select(node: Node, start: number, end: number) {
  const range = document.createRange();
  range.setStart(node, start);
  range.setEnd(node, end);
  const selection = document.getSelection()!;
  selection.removeAllRanges();
  selection.addRange(range);
  fireEvent.mouseUp(node.parentElement!);
  // The bar reads the selection once it settles, after the mouse lets go.
  await new Promise((resolve) => setTimeout(resolve));
  flush();
}

/** The first text node of the PR's description, "Projects check their names before they get a bucket.". */
const descriptionText = () => document.createTreeWalker(screen.getByRole("region", { name: WHAT }).querySelector("p")!, NodeFilter.SHOW_TEXT).nextNode()!;

/** Selects the text of a line of the diff inside Pierre's shadow DOM. jsdom keeps no selection there,
 * so getComposedRanges, which WebKit and recent Chromium have, stands in with a range over it. */
async function selectLine(path: string, type: string, line?: number) {
  // Pierre may draw the lines again once it highlights them, so the range is over the line drawn now.
  const row = () => document.querySelector(`[data-path="${path}"] diffs-container`)?.shadowRoot?.querySelector(`[data-line-type="${type}"][data-line${line === undefined ? "" : `="${line}"`}]`);
  await waitFor(() => expect(row()).toBeTruthy(), { timeout: 15_000 });
  const selection = document.getSelection() as Selection & { getComposedRanges?: unknown };
  selection.getComposedRanges = () => {
    const range = document.createRange();
    range.selectNodeContents(row()!);
    return [range];
  };
  fireEvent.mouseUp(document.querySelector(`[data-path="${path}"]`)!);
  await new Promise((resolve) => setTimeout(resolve));
  flush();
}

const bar = () => screen.queryByRole("toolbar", { name: "Selected text" });
const panel = () => screen.queryByRole("complementary", { name: "Ask about this PR" });
const askBox = () => within(panel()!).getByRole("textbox", { name: "Question" });
const typeQuestion = (text: string) => fireEvent.input(askBox(), { target: { value: text } });
const sendQuestion = () => fireEvent.click(within(panel()!).getByRole("button", { name: /^(Ask|Asking…)/ }));

afterEach(() => {
  vi.useRealTimers();
  document.getSelection()?.removeAllRanges();
  const selection = document.getSelection();
  if (selection) Reflect.deleteProperty(selection, "getComposedRanges");
});

describe("selecting text in a review", () => {
  it("shows Ask and Comment at the selection, which Esc closes along with the selection", async () => {
    openReview(RUN);
    await walkthrough();
    expect(bar()).toBeNull();
    await select(descriptionText(), 0, 23);
    expect(bar()).toBeInTheDocument();
    expect(within(bar()!).getByRole("button", { name: "Ask A" })).toBeInTheDocument();
    expect(within(bar()!).getByRole("button", { name: "Comment C" })).toBeInTheDocument();
    press("Escape");
    expect(bar()).toBeNull();
    expect(document.getSelection()!.toString()).toBe("");
    // A selection outside the review, such as in its header, shows no bar.
    await select(document.createTreeWalker(screen.getByRole("button", { name: "Back to the list" }), NodeFilter.SHOW_TEXT).nextNode()!, 0, 4);
    expect(bar()).toBeNull();
  }, 30_000);

  it("asks about the selection in the Ask panel, which says it asks, then shows the answer, or Failed and why", async () => {
    const asked = gate();
    let refuse = true;
    const host = openReview(RUN, {}, {
      wait: (action) => (action === "ask" ? asked.promise : undefined),
      refuse: (action) => (action === "ask" && refuse ? "wooper-ask: the ask run exited 1 without an answer" : null),
      answer: (question) => `Answer to ${question}`,
    });
    await walkthrough();
    expect(screen.getByRole("button", { name: "Ask · PR · A" })).toHaveAttribute("aria-expanded", "false");
    await select(descriptionText(), 0, 23);
    press("a");
    expect(bar()).toBeNull();
    expect(panel()).toHaveTextContent(`Selected in ${WHAT}`);
    expect(panel()).toHaveTextContent("Projects check their na");
    expect(askBox()).toHaveAttribute("placeholder", "Ask about the selected text");

    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    typeQuestion("Why not keep slugify?");
    sendQuestion();
    expect(getStatus(panel()!)).toHaveTextContent(/^Asking…$/);
    expect(panel()).toHaveTextContent("Why not keep slugify?");
    vi.advanceTimersByTime(FEEDBACK_SLOW_MS);
    flush();
    expect(getStatus(panel()!)).toHaveTextContent("Asking… still working");
    vi.useRealTimers();
    asked.open();
    const failed = await within(panel()!).findByRole("alert");
    expect(failed).toHaveTextContent("Failed: wooper-ask: the ask run exited 1 without an answer");
    expect(failed.closest("[data-failed]")?.querySelector("strong")).toHaveTextContent("Failed:");
    // The question goes back in the box, to send again.
    expect(askBox()).toHaveValue("Why not keep slugify?");

    refuse = false;
    sendQuestion();
    await within(panel()!).findByText("Answer to Why not keep slugify?");
    expect(within(panel()!).queryByRole("alert")).toBeNull();
    expect(host.calls("ask").at(-1)).toEqual([RUN, "Why not keep slugify?", "--quote", "Projects check their na", "--from", WHAT, "--json"]);
  }, 30_000);

  it("labels the review with the AI that ran it", async () => {
    const record = reviewRecords().find((r) => r.run_id === RUN)!;
    openReview(RUN, { run: { repo: record.repo, pr: record.pr, head_sha: record.head_sha ?? undefined, agent: "codex" } });
    await walkthrough();
    expect(await screen.findByText("AI: Codex CLI", {}, SLOW)).toHaveClass("w-review-ai");
  }, 30_000);

  it("says what a re-review read: what changed since the earlier review, or the whole PR and why", async () => {
    const record = reviewRecords().find((r) => r.run_id === RUN)!;
    const run = { repo: record.repo, pr: record.pr, head_sha: record.head_sha ?? undefined };
    openReview(RUN, { run: { ...run, scope: { incremental: true, since_head: "abc1234def", reason: null } } });
    await walkthrough();
    expect(await screen.findByText("Reviewed what changed since abc1234", {}, SLOW)).toHaveClass("w-review-scope");
    const reason = "the reviewed head is gone";
    openReview(RUN, { run: { ...run, scope: { incremental: false, since_head: "abc1234def", reason } } });
    await walkthrough();
    expect(await screen.findByText(`Full review: ${reason}`, {}, SLOW)).toBeInTheDocument();
  }, 30_000);

  it("comments on selected prose in the review's message, quoting it", async () => {
    const host = openReview(RUN);
    await walkthrough();
    await select(descriptionText(), 0, 23);
    press("c");
    const box = screen.getByRole("dialog", { name: "Add to the review's message" });
    expect(box).toHaveTextContent(`quoting ${WHAT}`);
    fireEvent.input(within(box).getByRole("textbox", { name: "Comment" }), { target: { value: "Love this." } });
    fireEvent.click(within(box).getByRole("button", { name: /^Save draft/ }));
    // Saved, the box closes, and the decision bar's line says what it did, once.
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Add to the review's message" })).toBeNull());
    expect(screen.getAllByText("Added to the review's message. It goes out only when you submit the review.")).toHaveLength(1);
    expect(host.calls("draft").filter((args) => args[1] === "message").at(-1)).toEqual([RUN, "message", "> Projects check their na\n\nLove this."]);
  }, 30_000);

  it("comments on selected code as a draft comment on its line, which the draft list and Submit count", async () => {
    const host = openReview(RUN);
    await walkthrough();
    await selectLine("internal/projects/create.go", "change-deletion");
    expect(bar()).toBeInTheDocument();
    press("c");
    const box = screen.getByRole("dialog", { name: "Comment on internal/projects/create.go:11 (a removed line)" });
    fireEvent.input(within(box).getByRole("textbox", { name: "Comment" }), { target: { value: "Why drop slugify?" } });
    fireEvent.keyDown(within(box).getByRole("textbox", { name: "Comment" }), { key: "Enter", metaKey: true });
    // Saved, the box closes, the decision bar's line says so, and the focus goes to the new card's Edit
    // in the walkthrough's code, where the card shows under the line.
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    const said = screen.getByText("Added a draft comment on internal/projects/create.go:11 (a removed line). It goes out only when you submit the review.");
    expect(said).toHaveAttribute("role", "status");
    // The walkthrough shows create.go's code twice, and the focus goes to the card nearer the line.
    await waitFor(() => expect(document.activeElement).toHaveAccessibleName("Edit"), SLOW);
    const card = document.activeElement!.closest("section")!;
    expect(card).toHaveAccessibleName("Draft comment on create.go:11");
    expect(card).toHaveTextContent("Why drop slugify?");
    expect(host.calls("draft").filter((args) => args[1] === "add").at(-1)).toEqual([RUN, "add", "internal/projects/create.go", "LEFT", "11", "Why drop slugify?"]);
    fireEvent.click(screen.getByRole("button", { name: "Diff" }));
    fireEvent.click(await screen.findByRole("button", { name: /create\.go/ }, SLOW));
    expect(await screen.findByText("You · draft comment · create.go:11 · included", {}, SLOW)).toBeInTheDocument();
    expect(screen.getByRole("region", { name: "Submit review" })).toHaveTextContent("2 included · 0 left out");
  }, 30_000);

  it("says when the selected line has a draft comment, whose editor Edit it instead opens, and still takes a second comment", async () => {
    const host = openReview(RUN);
    await walkthrough();
    fireEvent.click(screen.getByRole("button", { name: "Diff" }));
    fireEvent.click(await screen.findByRole("button", { name: /name\.go/ }, SLOW));
    const card = await screen.findByRole("region", { name: "Draft comment on name.go:6" }, SLOW);
    await selectLine("internal/projects/name.go", "change-addition", 6);
    press("c");
    let box = screen.getByRole("dialog", { name: "Comment on internal/projects/name.go:6" });
    expect(box).toHaveTextContent("This line has a draft comment · Edit it instead");
    fireEvent.click(within(box).getByRole("button", { name: "Edit it instead" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(within(card).getByRole("textbox", { name: "Comment" })).toHaveValue("**nit:** `namePattern` lets `a--b` through.");
    fireEvent.click(within(card).getByRole("button", { name: "Cancel" }));

    // Typing on, the box adds a second comment on the line.
    await selectLine("internal/projects/name.go", "change-addition", 6);
    press("c");
    box = screen.getByRole("dialog", { name: "Comment on internal/projects/name.go:6" });
    fireEvent.input(within(box).getByRole("textbox", { name: "Comment" }), { target: { value: "Also a trailing dash?" } });
    fireEvent.click(within(box).getByRole("button", { name: /^Save draft/ }));
    await waitFor(() => expect(screen.getAllByRole("region", { name: "Draft comment on name.go:6" })).toHaveLength(2), SLOW);
    expect(host.calls("draft").filter((args) => args[1] === "add").at(-1)).toEqual([RUN, "add", "internal/projects/name.go", "RIGHT", "6", "Also a trailing dash?"]);
    await waitFor(() =>
      expect(screen.getByRole("region", { name: "Submit review" })).toHaveTextContent(
        "Added a draft comment on internal/projects/name.go:6. It goes out only when you submit the review.",
      ),
    );
    expect(screen.queryByRole("dialog")).toBeNull();
  }, 30_000);

  it("keeps the box, its text, and why when a save fails, and Esc closes it", async () => {
    openReview(RUN, {}, { refuse: (action, args) => (action === "draft" && args[1] === "add" ? "drafts.json is locked" : null) });
    await walkthrough();
    await selectLine("internal/projects/create.go", "change-deletion");
    press("c");
    const box = screen.getByRole("dialog", { name: "Comment on internal/projects/create.go:11 (a removed line)" });
    fireEvent.input(within(box).getByRole("textbox", { name: "Comment" }), { target: { value: "Why drop slugify?" } });
    fireEvent.click(within(box).getByRole("button", { name: /^Save draft/ }));
    await within(box).findByText("Failed:");
    expect(box).toHaveTextContent("drafts.json is locked");
    expect(screen.getByRole("dialog")).toBe(box);
    expect(within(box).getByRole("textbox", { name: "Comment" })).toHaveValue("Why drop slugify?");
    expect(screen.queryByText(/^Added a draft comment/)).toBeNull();
    press("Escape");
    expect(screen.queryByRole("dialog")).toBeNull();
  }, 30_000);

  it("asks about text selected in a draft comment, quoting it with the comment's file and line", async () => {
    const host = openReview(RUN, {}, { answer: () => "It allows a--b." });
    await walkthrough();
    fireEvent.click(screen.getByRole("button", { name: "Diff" }));
    fireEvent.click(await screen.findByRole("button", { name: /name\.go/ }, SLOW));
    const card = await screen.findByRole("region", { name: "Draft comment on name.go:6" }, SLOW);
    // The card has no Ask of its own: selecting its text is the way to ask about it.
    expect(within(card).queryByRole("button", { name: /^Ask/ })).toBeNull();
    // Pierre may move the card once it highlights the lines, which drops a selection made before, so
    // the test selects again until the bar shows.
    await waitFor(async () => {
      const words = within(card).getByText(/lets/, { selector: ".w-thread-body p" });
      const text = [...words.childNodes].find((node) => node.nodeType === Node.TEXT_NODE && node.textContent!.includes("lets"))!;
      await select(text, 1, 5);
      expect(bar()).toBeInTheDocument();
    }, SLOW);
    press("a");
    expect(panel()).toHaveTextContent("Selected in internal/projects/name.go:6");
    expect(panel()).toHaveTextContent("lets");
    typeQuestion("Is a--b wrong?");
    sendQuestion();
    await within(panel()!).findByText("It allows a--b.");
    expect(host.calls("ask").at(-1)).toEqual([RUN, "Is a--b wrong?", "--quote", "lets", "--from", "internal/projects/name.go:6", "--json"]);
  }, 30_000);

  it("turns an answer on a line of the diff into a draft comment from the conversation", async () => {
    const host = openReview(RUN, {}, { answer: () => "It returned a slug." });
    await walkthrough();
    await selectLine("internal/projects/create.go", "change-deletion");
    expect(bar()).toBeInTheDocument();
    press("a");
    expect(panel()).toHaveTextContent("Selected in internal/projects/create.go:11 (a removed line)");
    typeQuestion("What did it return?");
    sendQuestion();
    const add = await within(panel()!).findByRole("button", { name: "Add the answer as a draft comment on create.go:11" }, SLOW);
    fireEvent.click(add);
    await within(panel()!).findByText(/^Added a draft comment on internal\/projects\/create.go:11/);
    const added = host.calls("draft").filter((args) => args[1] === "add").at(-1)!;
    expect(added.slice(0, 7)).toEqual([RUN, "add", "internal/projects/create.go", "LEFT", "11", "It returned a slug.", "--from-chat"]);
    expect(added[7]).toMatch(/^[0-9a-f]{32}$/);

    fireEvent.click(within(panel()!).getByRole("button", { name: "New question" }));
    press("Escape");
    fireEvent.click(screen.getByRole("button", { name: "Diff" }));
    fireEvent.click(await screen.findByRole("button", { name: /create\.go/ }, SLOW));
    expect(await screen.findByText("From Ask · draft comment · create.go:11 · included", {}, SLOW)).toBeInTheDocument();
  }, 30_000);

  it("says Added instead of offering an answer's draft comment again while the comment is in the drafts, and offers it again once the comment is gone", async () => {
    const host = openReview(RUN, {}, { answer: () => "It returned a slug." });
    await walkthrough();
    await selectLine("internal/projects/create.go", "change-deletion");
    press("a");
    typeQuestion("What did it return?");
    sendQuestion();
    fireEvent.click(await within(panel()!).findByRole("button", { name: "Add the answer as a draft comment on create.go:11" }, SLOW));
    expect(await within(panel()!).findByRole("button", { name: "Added" })).toBeDisabled();
    expect(within(panel()!).queryByRole("button", { name: "Add the answer as a draft comment on create.go:11" })).toBeNull();
    expect(host.calls("draft").filter((args) => args[1] === "add")).toHaveLength(1);

    host.changeFromElsewhere(RUN, "remove", "you-1");
    expect(await within(panel()!).findByRole("button", { name: "Add the answer as a draft comment on create.go:11" }, SLOW)).toBeEnabled();
  }, 30_000);
});

describe("swarm mode", () => {
  it("starts the swarm's agents, shows the first one's chat, and names each by its angle", async () => {
    const host = openReview(RUN, {});
    await walkthrough();
    fireEvent.click(screen.getByRole("button", { name: "Ask · PR · A" }));
    // [swarm] agents in Settings says how many start, so the button promises no number before it runs.
    expect(within(panel()!).getByRole("button", { name: "Swarm" }).title).not.toMatch(/\d/);
    expect(within(panel()!).getByText(/Swarm starts agents/).textContent).not.toMatch(/\d agents/);
    fireEvent.click(within(panel()!).getByRole("button", { name: "Swarm" }));
    await waitFor(() => expect(host.calls("swarm")).toEqual([[RUN, "--json"]]), SLOW);
    // The first agent's chat shows, with its brief as its first message.
    expect((await within(panel()!).findAllByText(/Your angle: Edge-case inputs\./, undefined, SLOW)).length).toBeGreaterThan(0);
    // The others are listed by their angles.
    await waitFor(() => expect(panel()).toHaveTextContent("Other conversations · 3"), SLOW);
    for (const title of ["Failure paths", "Concurrency and ordering", "Callers and stored data"])
      expect(within(panel()!).getByRole("button", { name: new RegExp(`Swarm · ${title}`) })).toBeInTheDocument();
  }, 30_000);

  it("names the change capture's and the fix agent's conversations by what they do, not as swarm agents", () => {
    const job = (kind: AskChat["kind"], angle?: string): AskChat => ({
      id: "a".repeat(32),
      run_id: RUN,
      agent: "claude",
      choice: { ai: "claude" },
      level: "auto",
      place: "mac",
      quote: null,
      from: null,
      finding: null,
      started_at: "2031-07-27T01:00:00Z",
      context: null,
      chat: { format: 1, id: "a".repeat(32), status: "idle", items: [{ kind: "user", id: "u", text: "brief", at: 0 }], queue: [], queue_held: false, context: null, first_seq: 0, has_older: false, has_newer: false, total: 1 },
      kind,
      angle,
    });
    expect(chatName(job("swarm", "inputs"))).toBe("Swarm · Edge-case inputs");
    expect(chatName(job("capture"))).toBe("Capture the change");
    expect(chatName(job("fixes"))).toBe("Fixes");
    expect(chatName(job("ask"))).toBe("brief");
  });

  it("says why when the swarm cannot start", async () => {
    openReview(RUN, {}, { refuse: (action) => (action === "swarm" ? "wooper-swarm: the inputs agent's ask ended before it started (exit 1): the review is still running" : null) });
    await walkthrough();
    fireEvent.click(screen.getByRole("button", { name: "Ask · PR · A" }));
    fireEvent.click(within(panel()!).getByRole("button", { name: "Swarm" }));
    expect(await within(panel()!).findByText(/the review is still running/)).toBeInTheDocument();
    expect(within(panel()!).getByRole("button", { name: "Swarm" })).toBeEnabled();
  }, 30_000);
});

describe("the Ask panel in a narrow pane", () => {
  it("hides the hint to select text in the review while the panel covers the review", async () => {
    const removeCss = usePageCss();
    try {
      openReview(RUN);
      await walkthrough();
      press("a");
      const hint = await within(panel()!).findByText(/select text in the review and press A/);
      expect(hint).toHaveClass("ask-select-hint");
      expect(hint.textContent).toBe(", or select text in the review and press A");
      expect(hint.parentElement).toHaveTextContent(/^Ask anything about this pull request, or select text in the review and press A\. /);
      // The rule that covers the review with the panel hides the hint too; jsdom applies no container
      // query, so check:webkit checks that it hides.
      const covering = [...document.styleSheets]
        .flatMap((sheet) => [...sheet.cssRules])
        .filter((rule): rule is CSSGroupingRule & { conditionText: string } => "conditionText" in rule && /w-page-body \(max-width: 44rem\)/.test(String(rule.conditionText)));
      const hidden = covering.flatMap((rule) => [...rule.cssRules]).find((rule) => rule instanceof CSSStyleRule && rule.selectorText === ".ask-select-hint") as CSSStyleRule | undefined;
      expect(hidden?.style.display).toBe("none");
    } finally {
      removeCss();
    }
  }, 30_000);
});

describe("resizing the Ask panel", () => {
  afterEach(() => askWidth.save(ASK_WIDTH.initial));
  const handle = () => within(panel()!).getByRole("separator", { name: "Resize the Ask panel" });
  const width = () => panel()!.style.getPropertyValue("--ask-width");
  const key = (name: string, init: object = {}) => fireEvent.keyDown(handle(), { key: name, ...init });

  it("widens and narrows the panel from its handle by keyboard, between 320 pixels and 70% of the window, and keeps the width for the panel's next opening", async () => {
    openReview(RUN);
    await walkthrough();
    press("a");
    // jsdom's window is 1024 pixels wide, so the panel goes up to 716.
    expect(handle()).toHaveAttribute("aria-orientation", "vertical");
    expect(handle()).toHaveAttribute("aria-controls", panel()!.id);
    expect(handle()).toHaveAttribute("tabindex", "0");
    expect([handle().getAttribute("aria-valuemin"), handle().getAttribute("aria-valuenow"), handle().getAttribute("aria-valuemax")]).toEqual(["320", "420", "716"]);
    expect(width()).toBe("420px");
    // ← moves the panel's edge left, widening it; → narrows it; Shift takes four steps.
    key("ArrowLeft");
    expect(handle()).toHaveAttribute("aria-valuenow", "436");
    expect(width()).toBe("436px");
    key("ArrowRight", { shiftKey: true });
    expect(handle()).toHaveAttribute("aria-valuenow", "372");
    key("Home");
    expect(handle()).toHaveAttribute("aria-valuenow", "320");
    key("ArrowRight");
    expect(handle()).toHaveAttribute("aria-valuenow", "320");
    key("End");
    expect(handle()).toHaveAttribute("aria-valuenow", "716");
    expect(handle()).toHaveAttribute("aria-valuetext", "716 pixels wide");
    key("ArrowLeft");
    expect(handle()).toHaveAttribute("aria-valuenow", "716");

    // Folded and opened again, the panel keeps its width.
    fireEvent.click(within(panel()!).getByRole("button", { name: "Fold the Ask panel" }));
    expect(panel()).toBeNull();
    press("a");
    expect(width()).toBe("716px");
    expect(askWidth.kept()).toBe(716);

    // A double-click puts it back at its first width.
    dom.dblClick(handle());
    flush();
    expect(handle()).toHaveAttribute("aria-valuenow", "420");
    expect(askWidth.kept()).toBe(420);
  }, 30_000);

  it("resizes the panel by dragging its handle, keeping the width once the drag ends", async () => {
    openReview(RUN);
    await walkthrough();
    press("a");
    dom.pointerDown(handle(), { button: 0, pointerId: 1, clientX: 600 });
    flush();
    expect(document.body).toHaveClass("ask-resizing");
    // Dragged 100 pixels left, the panel is 100 pixels wider; the width is kept only once the drag ends.
    dom.pointerMove(handle(), { pointerId: 1, clientX: 500 });
    flush();
    expect(handle()).toHaveAttribute("aria-valuenow", "520");
    expect(askWidth.kept()).toBe(420);
    // Past the window's 70%, the panel stops at it.
    dom.pointerMove(handle(), { pointerId: 1, clientX: 0 });
    flush();
    expect(handle()).toHaveAttribute("aria-valuenow", "716");
    dom.pointerMove(handle(), { pointerId: 1, clientX: 450 });
    dom.pointerUp(handle(), { pointerId: 1, clientX: 450 });
    flush();
    expect(handle()).toHaveAttribute("aria-valuenow", "570");
    expect(askWidth.kept()).toBe(570);
    expect(document.body).not.toHaveClass("ask-resizing");
    // A move after the drag ended resizes nothing.
    dom.pointerMove(handle(), { pointerId: 1, clientX: 100 });
    flush();
    expect(handle()).toHaveAttribute("aria-valuenow", "570");
  }, 30_000);
});

describe("an answer in the Ask panel", () => {
  const rail = () => screen.getByRole("button", { name: "Ask · PR · A" });

  it("draws the dashed lines that frame an answer's insight, and its --- rules, as thin rules rather than code wider than the panel", async () => {
    const id = "a".repeat(32);
    const answer = "It allows a--b.\n\n`★ Insight ─────────────────`\n- Dashes repeat.\n`─────────────────`\n\n---\n\nThat is all.";
    const chat: AskChat = {
      id,
      run_id: RUN,
      agent: "claude",
      choice: { ai: "claude" },
      level: "auto",
      place: "mac",
      quote: null,
      from: null,
      finding: null,
      started_at: "2031-07-27T01:00:00Z",
      context: "Wooper review: example-org/widgets#133",
      chat: {
        format: 1,
        id,
        status: "idle",
        items: [
          { kind: "user", id: "u", text: "Is the pattern right?", at: 0 },
          { kind: "assistant", id: "a", text: answer, streaming: false },
          { kind: "ended", id: "e", reason: "completed", error: null },
        ],
        queue: [],
        queue_held: false,
        context: null,
        first_seq: 0,
        has_older: false,
        has_newer: false,
        total: 3,
      },
    };
    openReview(RUN, { chats: [chat] });
    await walkthrough();
    fireEvent.click(rail());
    fireEvent.click(within(panel()!).getByRole("button", { name: /Is the pattern right\?/ }));
    await waitFor(() => expect(panel()).toHaveTextContent("That is all."));
    const shown = panel()!.querySelector<HTMLElement>(".sc-message[data-role=assistant] .sc-message-body")!;
    expect(shown.querySelectorAll("hr")).toHaveLength(3);
    expect(within(shown).getByText("★ Insight").tagName).toBe("STRONG");
    expect(shown.textContent).not.toContain("─");
    expect(shown.querySelector("code")).toBeNull();
  }, 30_000);

  it("sends with ⌘↵ alone: plain Enter in the question box types a newline", async () => {
    const host = openReview(RUN, {});
    await walkthrough();
    fireEvent.click(rail());
    await waitFor(() => expect(panel()).toBeInTheDocument());
    const box = within(panel()!).getByRole("textbox", { name: "Question" });
    fireEvent.input(box, { target: { value: "first line" } });
    const enter = new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true });
    box.dispatchEvent(enter);
    expect(enter.defaultPrevented).toBe(false);
    expect(host.calls("ask")).toEqual([]);
    expect(within(panel()!).getByRole("button", { name: "Ask" })).toBeEnabled();
    // The box's send button is an icon, so the line under the box names the key that sends.
    expect(panel()!.querySelector(".ask-composer-hint")).toHaveTextContent("⌘↵ asks");
  }, 30_000);
});
