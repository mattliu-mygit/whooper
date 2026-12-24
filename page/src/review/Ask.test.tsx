import { fireEvent as dom, screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";
import { FEEDBACK_SLOW_MS } from "solid-ditto";
import { NAME_RUN, reviewRecords } from "../fixtures";
import type { Ask } from "../protocol";
import { ASK_WIDTH, askWidth } from "./askWidth";
import { DRAFT_PREFIX } from "./answerDrafts";
import { threadName } from "./Ask";
import { usePageCss } from "../test/layout";
import { enabled, fireEvent, follows, openReview, press, SLOW, walkthrough } from "../test/review";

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
      refuse: (action) => (action === "ask" && refuse ? "whooper-ask: the ask run exited 1 without an answer" : null),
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
    expect(within(panel()!).getByRole("status")).toHaveTextContent(/^Asking…$/);
    expect(panel()).toHaveTextContent("Why not keep slugify?");
    vi.advanceTimersByTime(FEEDBACK_SLOW_MS);
    flush();
    expect(within(panel()!).getByRole("status")).toHaveTextContent("Asking… still working");
    vi.useRealTimers();
    asked.open();
    const failed = await within(panel()!).findByRole("alert");
    expect(failed).toHaveTextContent("Failed: whooper-ask: the ask run exited 1 without an answer");
    expect(failed.closest("[data-failed]")?.querySelector("strong")).toHaveTextContent("Failed:");
    // The question goes back in the box, to send again.
    expect(askBox()).toHaveValue("Why not keep slugify?");

    refuse = false;
    sendQuestion();
    await within(panel()!).findByText("Answer to Why not keep slugify?");
    expect(within(panel()!).queryByRole("alert")).toBeNull();
    expect(host.calls("ask").at(-1)).toEqual([RUN, "Why not keep slugify?", "--quote", "Projects check their na", "--from", WHAT, "--json"]);
    expect(askBox()).toHaveAttribute("placeholder", "Ask a follow-up");
  }, 30_000);

  it("asks a follow-up in the same conversation, and the conversations come back with the review", async () => {
    const earlier: Ask = { id: 1, thread: 1, question: "Is the pattern right?", finding: null, quote: null, from: null, answer: "It allows a--b." };
    const host = openReview(RUN, { asks: [earlier] }, { answer: (question) => `Answer to ${question}` });
    await walkthrough();
    // A click on the rail opens the panel without a selection, on a new question about the whole PR.
    fireEvent.click(screen.getByRole("button", { name: "Ask · PR · A" }));
    expect(askBox()).toHaveAttribute("placeholder", "Ask about this PR");
    expect(panel()).toHaveTextContent("Other conversations · 1");
    typeQuestion("Who calls ValidateName?");
    sendQuestion();
    await within(panel()!).findByText("Answer to Who calls ValidateName?");
    // The answer may show from a read of whooper ask's record a moment before the call's own reply ends the Asking….
    typeQuestion("And from the API?");
    await enabled(() => within(panel()!).getByRole("button", { name: /^Ask/ }));
    sendQuestion();
    await within(panel()!).findByText("Answer to And from the API?");
    expect(host.calls("ask").map((args) => args.slice(1))).toEqual([
      ["Who calls ValidateName?", "--json"],
      ["And from the API?", "--thread", "2", "--json"],
    ]);
    expect(panel()).toHaveTextContent("Who calls ValidateName?");

    // The earlier conversation opens from the list, and a follow-up there continues it.
    fireEvent.click(within(panel()!).getByRole("button", { name: /Is the pattern right\?/ }));
    expect(panel()).toHaveTextContent("It allows a--b.");
    expect(panel()).not.toHaveTextContent("And from the API?");

    // Esc folds the panel; A opens it again.
    fireEvent.keyDown(askBox(), { key: "Escape" });
    expect(panel()).toBeNull();
    press("a");
    expect(panel()).toBeInTheDocument();

    // Opened again, the review lists every conversation whooper-show reads from its asks.
    host.open("/");
    await waitFor(() => expect(screen.queryByRole("button", { name: "Ask · PR · A" })).toBeNull());
    host.open(`/reviews/${RUN}`);
    await walkthrough();
    fireEvent.click(await screen.findByRole("button", { name: "Ask · PR · A" }, SLOW));
    expect(panel()).toHaveTextContent("Other conversations · 2");
  }, 30_000);

  it("labels the review and each ask with the AI that ran it", async () => {
    const record = reviewRecords().find((r) => r.run_id === RUN)!;
    const earlier: Ask = { id: 1, thread: 1, question: "Is the pattern right?", finding: null, quote: null, from: null, answer: "It allows a--b.", agent: "devin" };
    openReview(RUN, { run: { repo: record.repo, pr: record.pr, head_sha: record.head_sha ?? undefined, agent: "codex" }, asks: [earlier] });
    await walkthrough();
    expect(await screen.findByText("AI: Codex CLI", {}, SLOW)).toHaveClass("w-review-ai");
    fireEvent.click(screen.getByRole("button", { name: "Ask · PR · A" }));
    fireEvent.click(within(panel()!).getByRole("button", { name: /Is the pattern right\?/ }));
    expect(within(panel()!).getByText("AI: Devin")).toBeInTheDocument();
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

  it("turns an answer on a line of the diff into a draft comment from the ask", async () => {
    const host = openReview(RUN, {}, { answer: () => "It returned a slug." });
    await walkthrough();
    await selectLine("internal/projects/create.go", "change-deletion");
    expect(bar()).toBeInTheDocument();
    press("a");
    expect(panel()).toHaveTextContent("Selected in internal/projects/create.go:11 (a removed line)");
    typeQuestion("What did it return?");
    sendQuestion();
    const add = await within(panel()!).findByRole("button", { name: "Add as draft comment on create.go:11" });
    fireEvent.click(add);
    await within(panel()!).findByText(/^Added a draft comment on internal\/projects\/create.go:11/);
    const asked = host.calls("ask").length;
    expect(host.calls("draft").filter((args) => args[1] === "add").at(-1)).toEqual([
      RUN,
      "add",
      "internal/projects/create.go",
      "LEFT",
      "11",
      "It returned a slug.",
      "--from-ask",
      String(asked),
    ]);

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
    fireEvent.click(await within(panel()!).findByRole("button", { name: "Add as draft comment on create.go:11" }));
    expect(await within(panel()!).findByRole("button", { name: "Added" })).toBeDisabled();
    expect(within(panel()!).queryByRole("button", { name: "Add as draft comment on create.go:11" })).toBeNull();
    expect(host.calls("draft").filter((args) => args[1] === "add")).toHaveLength(1);

    host.changeFromElsewhere(RUN, "remove", "you-1");
    expect(await within(panel()!).findByRole("button", { name: "Add as draft comment on create.go:11" }, SLOW)).toBeEnabled();
  }, 30_000);
});

describe("swarm mode", () => {
  it("starts the swarm's agents, shows the first one's conversation, and names each by its angle", async () => {
    const host = openReview(RUN, {}, { answer: (question) => `Broke it: ${question.split(". ")[1]}` });
    await walkthrough();
    fireEvent.click(screen.getByRole("button", { name: "Ask · PR · A" }));
    // [swarm] agents in Settings says how many start, so the button promises no number before it runs.
    expect(within(panel()!).getByRole("button", { name: "Swarm" }).title).not.toMatch(/\d/);
    expect(within(panel()!).getByText(/Swarm starts agents/).textContent).not.toMatch(/\d agents/);
    fireEvent.click(within(panel()!).getByRole("button", { name: "Swarm" }));
    expect(await within(panel()!).findByText("Started 4 agents trying to break this PR.")).toBeInTheDocument();
    expect(host.calls("swarm")).toEqual([[RUN, "--json"]]);
    // The first agent's conversation shows, named by its angle, with its brief folded and its answer.
    expect(within(panel()!).getByText("Swarm agent · Edge-case inputs: try to break this PR")).toBeInTheDocument();
    expect(within(panel()!).getByText("Broke it: Your angle: Edge-case inputs.")).toBeInTheDocument();
    // The others are listed by their angles.
    expect(panel()).toHaveTextContent("Other conversations · 3");
    for (const title of ["Failure paths", "Concurrency and ordering", "Callers and stored data"])
      expect(within(panel()!).getByRole("button", { name: new RegExp(`Swarm · ${title}`) })).toBeInTheDocument();
  }, 30_000);

  it("names the change capture's and the fix agent's conversations by what they do, not as swarm agents", () => {
    const first = (angle: string, title: string): Ask => ({ id: 1, thread: 1, finding: null, question: "brief", swarm: { angle, title } });
    expect(threadName(first("inputs", "Edge-case inputs"))).toBe("Swarm · Edge-case inputs");
    expect(threadName(first("capture", "Change capture"))).toBe("Change capture");
    expect(threadName(first("fixes", "Fixes"))).toBe("Fixes");
  });

  it("says why when the swarm cannot start", async () => {
    openReview(RUN, {}, { refuse: (action) => (action === "swarm" ? "whooper-swarm: the inputs agent's ask ended before it started (exit 1): the review is still running" : null) });
    await walkthrough();
    fireEvent.click(screen.getByRole("button", { name: "Ask · PR · A" }));
    fireEvent.click(within(panel()!).getByRole("button", { name: "Swarm" }));
    expect(await within(panel()!).findByText(/the review is still running/)).toBeInTheDocument();
    expect(within(panel()!).getByRole("button", { name: "Swarm" })).toBeEnabled();
  }, 30_000);
});

describe("drafting comments from an answer", () => {
  // Three drafts: one on a changed line, one citing a line outside the diff, which goes in the review
  // message with a note, and one for the review message.
  const DRAFTED = [
    "### internal/projects/create.go:11",
    "**question:** Old projects skip this check.",
    "",
    "### internal/projects/name.go:40",
    "The pattern allows `a--b`.",
    "",
    "### Review message",
    "Approving.",
  ].join("\n");
  const answers = (question: string) => (question.startsWith(DRAFT_PREFIX) ? DRAFTED : "It returned a slug.");
  const tray = () => within(panel()!).getByRole("region", { name: "Drafts from this answer" });
  const draftBox = (n: number) => within(tray()).getByRole("textbox", { name: `Draft ${n}` }) as HTMLTextAreaElement;
  /** The walkthrough's layer `id`, such as "create", which shows create.go's lines 10–15. */
  const layer = (id: string) => document.querySelector<HTMLElement>(`[data-layer="${id}"]`)!;
  const marker = (n: number, root: HTMLElement = document.body) => within(root).findByRole("button", { name: `Draft ${n} from Ask goes here` }, SLOW);
  const shows = (mode: "Walkthrough" | "Diff") => expect(screen.getByRole("button", { name: mode })).toHaveAttribute("aria-pressed", "true");
  /** The Diff's list of changed files' button for `name`, such as "create.go". */
  const fileButton = (name: string) => within(screen.getByRole("navigation", { name: "Changed files" })).getByRole("button", { name: new RegExp(name.replace(".", "\\.")) });
  const messages = (host: ReturnType<typeof openReview>) => host.calls("draft").filter((args) => args[1] === "message");
  const adds = (host: ReturnType<typeof openReview>) => host.calls("draft").filter((args) => args[1] === "add");

  async function askAndDraft(options: Parameters<typeof openReview>[2] = {}, shown: Parameters<typeof openReview>[1] = {}) {
    const host = openReview(RUN, shown, { answer: answers, ...options });
    await walkthrough();
    press("a");
    typeQuestion("What does it return?");
    sendQuestion();
    fireEvent.click(await within(panel()!).findByRole("button", { name: "Draft comments" }));
    return host;
  }

  /** Records the line each Diff scrolls into view, as data-column-number names it, while `run` runs. */
  async function scrolls(run: (scrolled: ReturnType<typeof vi.fn>) => Promise<void>) {
    const scrolled = vi.fn();
    Element.prototype.scrollIntoView = function (this: Element) {
      scrolled(this.getAttribute("data-column-number"));
    };
    try {
      await run(scrolled);
    } finally {
      // @ts-expect-error jsdom has no scrollIntoView; the test put one in for itself.
      delete Element.prototype.scrollIntoView;
    }
  }

  it("lists the drafts under the answer, each with its place, code line, and text, marks each line, and changes nothing until Add", async () => {
    const host = await askAndDraft({}, { drafts: { event: "COMMENT", message: "Looks good.", findings: {} } });
    const drafting = host.calls("ask").at(-1)!;
    expect(drafting[1]).toMatch(/^Draft my review comments from your answer to "What does it return\?"\./);
    expect(drafting[1]).toContain("### Review message");
    expect(drafting).toContain("--thread");
    await within(panel()!).findByRole("button", { name: "Add all 3" }, SLOW);
    expect(tray()).toHaveTextContent("3 drafts · nothing changes until you add them");
    expect(tray()).toHaveTextContent("On create.go:11");
    expect(within(tray()).getByLabelText("Code on create.go:11")).toHaveTextContent("if err := ValidateName(name); err != nil {");
    expect(tray()).toHaveTextContent("Line 40 of name.go isn't in the diff, so this goes in the review message.");
    expect(draftBox(1).value).toBe("**question:** Old projects skip this check.");
    expect(host.calls("draft")).toEqual([]);
    shows("Walkthrough");
    // At the line itself, only a one-line marker: the draft's text is edited in the list.
    expect(await marker(1, layer("create"))).toBeInTheDocument();
    expect(within(layer("create")).queryByRole("textbox", { name: "Draft 1" })).toBeNull();

    fireEvent.input(draftBox(1), { target: { value: "**question:** Do old projects skip this?" } });
    fireEvent.click(within(tray()).getAllByRole("button", { name: "Add" })[0]);
    await within(tray()).findByText(/^Added draft 1 on create.go:11\./);
    expect(adds(host)).toEqual([[RUN, "add", "internal/projects/create.go", "RIGHT", "11", "**question:** Do old projects skip this?", "--from-ask", String(host.calls("ask").length - 1)]]);
    await waitFor(() => expect(within(layer("create")).queryByRole("button", { name: "Draft 1 from Ask goes here" })).toBeNull());
    expect(tray()).toHaveTextContent("Added on create.go:11");

    fireEvent.click(within(tray()).getByRole("button", { name: "Add all 2" }));
    await within(tray()).findByText(/^Added 2 drafts: in the review message\./);
    expect(messages(host).at(-1)).toEqual([RUN, "message", "Looks good.\n\nAI comment (vetted)\n\nThe pattern allows `a--b`.\n\nApproving."]);
    expect(within(tray()).queryByRole("button", { name: /^Add all/ })).toBeNull();
    fireEvent.click(within(tray()).getByRole("button", { name: "Undo" }));
    await within(tray()).findByText("Undone. The drafts show again.");
    expect(messages(host).at(-1)).toEqual([RUN, "message", "Looks good."]);
    expect(within(tray()).getByRole("button", { name: "Add all 2" })).toBeInTheDocument();
  }, 30_000);

  it("moves a draft with its Move menu to another changed line or the review message, and Replace replaces the message", async () => {
    const host = await askAndDraft({}, { drafts: { event: "COMMENT", message: "Looks good.", findings: {} } });
    await within(panel()!).findByRole("button", { name: "Add all 3" }, SLOW);
    fireEvent.click(within(tray()).getByRole("button", { name: "Move draft 1" }));
    const menu = await screen.findByRole("menu", { name: "Places for draft 1" });
    expect(within(menu).queryByRole("menuitem", { name: /Pick a line/ })).toBeNull();
    fireEvent.click(within(within(menu).getByRole("group", { name: "internal/projects/name.go" })).getByRole("menuitem", { name: /func ValidateName/ }));
    expect(await within(tray()).findByText(/^Draft 1 moves from create.go:11 to name.go:9\./)).toBeInTheDocument();
    expect(tray()).toHaveTextContent("On name.go:9");
    shows("Walkthrough");
    // The marker moves to the layer that shows name.go:9.
    expect(await marker(1, layer("rule"))).toBeInTheDocument();
    expect(within(layer("create")).queryByRole("button", { name: "Draft 1 from Ask goes here" })).toBeNull();

    fireEvent.click(within(tray()).getByRole("button", { name: "Move draft 3" }));
    const third = await screen.findByRole("menu", { name: "Places for draft 3" });
    expect(within(third).getByRole("menuitem", { name: /^Review message/ })).toBeDisabled();
    press("Escape");
    expect(screen.queryByRole("menu")).toBeNull();

    fireEvent.click(within(tray()).getAllByRole("radio", { name: "Replace" })[0]);
    fireEvent.click(within(tray()).getByRole("button", { name: "Add all 3" }));
    await within(tray()).findByText(/^Added 3 drafts/);
    expect(adds(host).map((args) => args.slice(2, 5))).toEqual([["internal/projects/name.go", "RIGHT", "9"]]);
    expect(messages(host).at(-1)).toEqual([RUN, "message", "AI comment (vetted)\n\nThe pattern allows `a--b`.\n\nApproving."]);
  }, 30_000);

  it("shows a draft's line in the walkthrough from its place, opening the folded layer that holds it", async () => {
    await askAndDraft();
    await within(panel()!).findByRole("button", { name: "Add all 3" }, SLOW);
    fireEvent.click(screen.getByRole("button", { name: "Layer 2 read" }));
    await waitFor(() => expect(layer("create").querySelector('.walk-file[data-path="internal/projects/create.go"]')).toBeNull());
    await scrolls(async (scrolled) => {
      fireEvent.click(within(tray()).getByRole("button", { name: "On create.go:11" }));
      shows("Walkthrough");
      await waitFor(() => expect(layer("create").querySelector('.walk-file[data-path="internal/projects/create.go"][data-target]')).not.toBeNull(), SLOW);
      await waitFor(() => expect(scrolled).toHaveBeenCalledWith("11"), SLOW);
    });
  }, 30_000);

  it("shows a draft's line in the Diff from its place, staying in the Diff", async () => {
    await askAndDraft();
    await within(panel()!).findByRole("button", { name: "Add all 3" }, SLOW);
    fireEvent.click(screen.getByRole("button", { name: "Diff" }));
    shows("Diff");
    expect(fileButton("name.go")).toHaveAttribute("aria-current", "true");
    await scrolls(async (scrolled) => {
      fireEvent.click(within(tray()).getByRole("button", { name: "On create.go:11" }));
      shows("Diff");
      expect(fileButton("create.go")).toHaveAttribute("aria-current", "true");
      await waitFor(() => expect(scrolled).toHaveBeenCalledWith("11"), SLOW);
    });
    expect(await marker(1, await screen.findByRole("article", { name: "internal/projects/create.go" }, SLOW))).toBeInTheDocument();
    expect(within(tray()).queryByText(/Not in the walkthrough's excerpts/)).toBeNull();
  }, 30_000);

  it("says when no layer shows a draft's line, and Show in diff opens the Diff there, from which Back to walkthrough returns to the place and scroll the walkthrough had", async () => {
    await askAndDraft({ answer: (question: string) => (question.startsWith(DRAFT_PREFIX) ? "### internal/projects/create.go:16 (a removed line)\nslugify goes.\n\n### Review message\nApproving." : "It returned a slug.") });
    await within(panel()!).findByRole("button", { name: "Add all 2" }, SLOW);
    press("j");
    expect(screen.getByRole("tab", { name: /Two dashes pass/ })).toHaveAttribute("aria-selected", "true");
    const scroller = document.querySelector<HTMLElement>(".walk-scroll")!;
    scroller.scrollTop = 900;

    fireEvent.click(within(tray()).getByRole("button", { name: "On create.go:16 (a removed line)" }));
    shows("Walkthrough");
    const item = tray().querySelector<HTMLElement>('[data-draft-item="1"]')!;
    expect(item).toHaveTextContent("Not in the walkthrough's excerpts. Show in diff");
    fireEvent.click(within(item).getByRole("button", { name: "Show in diff" }));
    shows("Diff");
    expect(fileButton("create.go")).toHaveAttribute("aria-current", "true");
    expect(await marker(1, await screen.findByRole("article", { name: "internal/projects/create.go" }, SLOW))).toBeInTheDocument();

    fireEvent.click(within(item).getByRole("button", { name: "Back to walkthrough" }));
    shows("Walkthrough");
    await walkthrough();
    expect(screen.getByRole("tab", { name: /Two dashes pass/ })).toHaveAttribute("aria-selected", "true");
    await waitFor(() => expect(document.querySelector<HTMLElement>(".walk-scroll")!.scrollTop).toBe(900));
    expect(within(item).getByRole("button", { name: "Show in diff" })).toBeInTheDocument();
  }, 30_000);

  it("finds a draft in the Ask panel from the marker at its line, opening the panel on the draft's text", async () => {
    await askAndDraft();
    await within(panel()!).findByRole("button", { name: "Add all 3" }, SLOW);
    const at = await marker(1, layer("create"));
    fireEvent.keyDown(askBox(), { key: "Escape" });
    await waitFor(() => expect(panel()).toBeNull());
    fireEvent.click(at);
    await waitFor(() => expect(document.activeElement).toBe(draftBox(1)), SLOW);
    expect(tray().querySelector('[data-draft-item="1"]')).toHaveAttribute("data-flash");
  }, 30_000);

  it("opens the decision bar's message box from a review-message draft's place, with a marker for each draft that goes there", async () => {
    await askAndDraft();
    await within(panel()!).findByRole("button", { name: "Add all 3" }, SLOW);
    expect(screen.queryByRole("group", { name: "Your decision" })).toBeNull();
    fireEvent.click(within(tray()).getAllByRole("button", { name: "In the review message" })[0]);
    const decision = await screen.findByRole("group", { name: "Your decision" });
    await waitFor(() => expect(document.activeElement).toBe(within(decision).getByRole("textbox", { name: "Review message" })));
    expect(within(decision).getByRole("button", { name: "Draft 2 from Ask goes here" })).toBeInTheDocument();
    fireEvent.click(within(decision).getByRole("button", { name: "Draft 3 from Ask goes here" }));
    await waitFor(() => expect(document.activeElement).toBe(draftBox(3)), SLOW);
  }, 30_000);

  it("offers the answer as written, for the review message, when drafting fails", async () => {
    await askAndDraft({ askFails: (question) => (question.startsWith(DRAFT_PREFIX) ? "the agent's session ended." : null) });
    await within(panel()!).findByText(/^Couldn't draft comments:/, {}, SLOW);
    expect(tray()).toHaveTextContent("the agent's session ended.");
    expect(tray()).toHaveTextContent("1 draft · nothing changes until you add them");
    expect(tray()).toHaveTextContent("In the review message");
    expect(within(tray()).queryByRole("button", { name: /^Add all/ })).toBeNull();
    expect(draftBox(1).value).toBe("It returned a slug.");
  }, 30_000);

  // The lost-message race: the click that adds the draft takes the focus from the decision's box,
  // whose change event saves the note first, and the draft goes after what that save wrote.
  it("keeps the note typed in the decision's box when the same click adds a draft to the message", async () => {
    const host = await askAndDraft({ answer: (question: string) => (question.startsWith(DRAFT_PREFIX) ? "### Review message\nApproving." : "It returned a slug.") });
    const add = await within(panel()!).findByRole("button", { name: "Add" }, SLOW);
    press("d");
    const box = screen.getByRole("textbox", { name: "Review message" }) as HTMLTextAreaElement;
    fireEvent.input(box, { target: { value: "My own note" } });
    fireEvent.change(box, { target: { value: "My own note" } });
    fireEvent.click(add);
    const both = "My own note\n\nAI comment (vetted)\n\nApproving.";
    await waitFor(() => expect(messages(host).at(-1)).toEqual([RUN, "message", both]));
    await waitFor(() => expect(box.value).toBe(both));
  }, 30_000);
});

// In a narrow pane the Ask panel covers the review, so its hint to select text in the review and
// press A pointed at nothing the user could see.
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

describe("an ask the user leaves", () => {
  const rail = () => screen.getByRole("button", { name: "Ask · PR · A" });
  const answered: Ask = { id: 1, thread: 1, question: "Is the pattern right?", finding: null, quote: null, from: null, answer: "It allows a--b.", status: "answered" };

  it("shows a question still being answered when the review opens, then its answer once whooper ask saves it", async () => {
    const asking: Ask = { id: 2, thread: 1, question: "And from the API?", finding: null, status: "asking", started_at: new Date(Date.now() - 20_000).toISOString() };
    const host = openReview(RUN, { asks: [answered, asking] });
    await walkthrough();
    // The panel opens by itself on the conversation whose newest question has no answer yet.
    await waitFor(() => expect(panel()).toBeInTheDocument());
    expect(panel()).toHaveTextContent("It allows a--b.");
    expect(panel()).toHaveTextContent("And from the API?");
    expect(within(panel()!).getByRole("status")).toHaveTextContent("Asking… still working");
    host.answerFromElsewhere(RUN, 2, "The handler calls it too.");
    await within(panel()!).findByText("The handler calls it too.");
    expect(within(panel()!).queryByRole("status")).toBeNull();
    expect(host.calls("ask")).toEqual([]);
  }, 30_000);

  it("draws the dashed lines that frame an answer's insight, and its --- rules, as thin rules rather than code wider than the panel", async () => {
    const framed: Ask = { ...answered, answer: "It allows a--b.\n\n`★ Insight ─────────────────`\n- Dashes repeat.\n`─────────────────`\n\n---\n\nThat is all." };
    openReview(RUN, { asks: [framed] });
    await walkthrough();
    fireEvent.click(rail());
    fireEvent.click(within(panel()!).getByRole("button", { name: /Is the pattern right\?/ }));
    await waitFor(() => expect(panel()).toHaveTextContent("That is all."));
    const answer = panel()!.querySelector<HTMLElement>(".sc-message[data-role=assistant] .sc-message-body")!;
    expect(answer.querySelectorAll("hr")).toHaveLength(3);
    expect(within(answer).getByText("★ Insight").tagName).toBe("STRONG");
    expect(answer.textContent).not.toContain("─");
    expect(answer.querySelector("code")).toBeNull();
  }, 30_000);

  it("keeps asking a question the user leaves, which shows as asking on coming back and then its answer", async () => {
    const asked = gate();
    const host = openReview(RUN, {}, { wait: (action) => (action === "ask" ? asked.promise : undefined), answer: (question) => `Answer to ${question}` });
    await walkthrough();
    fireEvent.click(rail());
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    typeQuestion("Who calls ValidateName?");
    sendQuestion();
    expect(within(panel()!).getByRole("status")).toHaveTextContent(/^Asking…$/);
    vi.useRealTimers();
    // whooper ask's record arrives with a read of the review, and the question shows once, in its own conversation.
    await waitFor(() => expect(askBox()).toHaveAttribute("placeholder", "Ask a follow-up"));
    expect(within(panel()!).getAllByText("Who calls ValidateName?")).toHaveLength(1);
    expect(within(panel()!).getByRole("status")).toHaveTextContent(/^Asking…/);

    host.open("/");
    await waitFor(() => expect(screen.queryByRole("button", { name: "Ask · PR · A" })).toBeNull());
    host.open(`/reviews/${RUN}`);
    await walkthrough();
    await waitFor(() => expect(panel()).toHaveTextContent("Who calls ValidateName?"));
    expect(within(panel()!).getByRole("status")).toHaveTextContent(/^Asking…/);
    asked.open();
    await within(panel()!).findByText("Answer to Who calls ValidateName?");
    expect(within(panel()!).queryByRole("status")).toBeNull();
    expect(host.calls("ask")).toEqual([[RUN, "Who calls ValidateName?", "--json"]]);
  }, 30_000);

  it("shows the answer as it streams in, reading only the review's asks for it, then the answer in its place", async () => {
    const asked = gate();
    const host = openReview(RUN, {}, { wait: (action) => (action === "ask" ? asked.promise : undefined), answer: () => "They hide **a** change from the reader." });
    await walkthrough();
    fireEvent.click(rail());
    typeQuestion("Why is it bad?");
    sendQuestion();
    await waitFor(() => expect(askBox()).toHaveAttribute("placeholder", "Ask a follow-up"));
    const reads = (asksOnly: boolean) => host.calls("show-review").filter((args) => (args[1] === "--asks") === asksOnly).length;
    const [reviews, lists] = [reads(false), host.calls("status").length + host.calls("reviews").length];

    host.streamAsk(RUN, 1, "They hide");
    const partial = await waitFor(() => {
      const text = panel()!.querySelector(".sc-streaming");
      expect(text).toHaveTextContent("They hide");
      return text!;
    });
    // It still says it asks, with the answer so far above.
    expect(within(panel()!).getByRole("status")).toHaveTextContent(/^Asking…/);
    expect(follows(partial, within(panel()!).getByRole("status"))).toBe(true);
    host.streamAsk(RUN, 1, "They hide **a** change");
    await waitFor(() => expect(partial).toHaveTextContent("They hide a change"));
    expect(partial.querySelector("strong")).toHaveTextContent("a");
    // The answer grows in the element it started in, and only the asks were read again, not the
    // whole review or the lists.
    expect(panel()!.querySelector(".sc-streaming")).toBe(partial);
    expect(reads(true)).toBeGreaterThanOrEqual(2);
    expect([reads(false), host.calls("status").length + host.calls("reviews").length]).toEqual([reviews, lists]);

    asked.open();
    await within(panel()!).findByText(/from the reader\./);
    expect(panel()!.querySelector(".sc-streaming")).toBeNull();
    expect(within(panel()!).queryByRole("status")).toBeNull();
  }, 30_000);

  it("lists what the agent did so far while it reads files before it answers, reading only the review's asks for it, even while the user types a follow-up", async () => {
    const asked = gate();
    const host = openReview(RUN, {}, { wait: (action) => (action === "ask" ? asked.promise : undefined), answer: () => "It reads the config." });
    await walkthrough();
    fireEvent.click(rail());
    typeQuestion("Where does it read the config?");
    sendQuestion();
    await waitFor(() => expect(askBox()).toHaveAttribute("placeholder", "Ask a follow-up"));
    askBox().focus();
    fireEvent.input(askBox(), { target: { value: "And" } });
    const reviews = () => host.calls("show-review").filter((args) => args.length === 1).length;
    const before = reviews();
    const steps = () => [...panel()!.querySelectorAll("[aria-label=\"What the agent did so far\"] li")].map((li) => li.textContent);

    host.stepAsk(RUN, 1, ["Reading diff.patch"]);
    await waitFor(() => expect(steps()).toEqual(["Reading diff.patch"]));
    expect(within(panel()!).getByRole("list", { name: "What the agent did so far" })).toBeInTheDocument();
    expect(within(panel()!).getByRole("status")).toHaveTextContent(/^Asking…/);
    host.stepAsk(RUN, 1, ["Reading diff.patch", "Searching for readConfig in head"]);
    await waitFor(() => expect(steps()).toEqual(["Reading diff.patch", "Searching for readConfig in head"]));
    host.streamAsk(RUN, 1, "It reads");
    await waitFor(() => expect(panel()!.querySelector(".sc-streaming")).toHaveTextContent("It reads"));
    expect(follows(panel()!.querySelector("[aria-label=\"What the agent did so far\"]")!, panel()!.querySelector(".sc-streaming")!)).toBe(true);
    // The review's own read waits while the user types; only the asks were read.
    expect(reviews()).toBe(before);
    expect((askBox() as HTMLTextAreaElement).value).toBe("And");
    expect(document.activeElement).toBe(askBox());

    askBox().blur();
    asked.open();
    await within(panel()!).findByText("It reads the config.");
    expect(panel()!.querySelector("[aria-label=\"What the agent did so far\"]")).toBeNull();
  }, 30_000);

  it("shows the answer so far of a question still being answered when the review opens, and goes on streaming it", async () => {
    const asking: Ask = { id: 2, thread: 1, question: "And from the API?", finding: null, status: "asking", started_at: new Date().toISOString(), partial: "The handler" };
    const host = openReview(RUN, { asks: [answered, asking] });
    await walkthrough();
    await waitFor(() => expect(panel()).toBeInTheDocument());
    expect(panel()!.querySelector(".sc-streaming")).toHaveTextContent("The handler");
    expect(within(panel()!).getByRole("status")).toHaveTextContent(/^Asking…/);
    host.streamAsk(RUN, 2, "The handler calls it");
    await waitFor(() => expect(panel()!.querySelector(".sc-streaming")).toHaveTextContent("The handler calls it"));
  }, 30_000);

  it("draws the conversation as a log of your questions and the agent's replies, the answer so far busy until it ends", async () => {
    const asking: Ask = { id: 2, thread: 1, question: "And from the API?", finding: null, status: "asking", started_at: new Date().toISOString(), partial: "The handler", agent: "claude" };
    openReview(RUN, { asks: [answered, asking] });
    await walkthrough();
    await waitFor(() => expect(panel()).toBeInTheDocument());
    const log = within(panel()!).getByRole("log", { name: "Conversation" });
    expect(within(log).getAllByRole("article", { name: "Your message" }).map((a) => a.textContent)).toEqual(["Is the pattern right?", "And from the API?"]);
    const replies = within(log).getAllByRole("article", { name: "Assistant message" });
    expect(replies).toHaveLength(2);
    expect(replies[1]).toHaveTextContent(/^AI: /);
    // Screen readers wait for the answer so far to settle, and Stop sits outside the status they read.
    expect(replies[1].querySelector(".sc-streaming")).toHaveAttribute("aria-busy", "true");
    expect(within(replies[1]).getByRole("status")).not.toContainElement(within(replies[1]).getByRole("button", { name: "Stop Esc" }));
    // Asking… itself isn't busy, so a screen reader reads it and its "still working" as they change.
    expect(within(replies[1]).getByRole("status")).not.toHaveAttribute("aria-busy");
  }, 30_000);

  it("sends with ⌘↵ alone: plain Enter in the question box types a newline", async () => {
    const host = openReview(RUN, { asks: [answered] });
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

  it("keeps the answer so far of an interrupted question over Interrupted and Retry", async () => {
    const interrupted: Ask = { id: 2, thread: 1, question: "And from the API?", finding: null, status: "interrupted", started_at: "2031-07-27T10:00:00Z", partial: "The handler calls it" };
    openReview(RUN, { asks: [answered, interrupted] });
    await walkthrough();
    await waitFor(() => expect(within(panel()!).getByRole("alert")).toHaveTextContent("Interrupted: the answer didn't finish."));
    expect(panel()!.querySelector(".sc-streaming")).toHaveTextContent("The handler calls it");
    expect(follows(panel()!.querySelector(".sc-streaming")!, within(panel()!).getByRole("alert"))).toBe(true);
    expect(within(panel()!).getByRole("button", { name: "Retry" })).toBeInTheDocument();
  }, 30_000);

  it("says why an interrupted question ended when its process printed something before it died", async () => {
    const error = "the ask's process ended without an answer; it printed:\nwhooper: File exists (os error 17)";
    const interrupted: Ask = { id: 2, thread: 1, question: "And from the API?", finding: null, status: "interrupted", started_at: "2031-07-27T10:00:00Z", error };
    openReview(RUN, { asks: [answered, interrupted] });
    await walkthrough();
    await waitFor(() => expect(within(panel()!).getByRole("alert")).toHaveTextContent("Interrupted: the answer didn't finish."));
    expect(within(panel()!).getByRole("alert")).toHaveTextContent("whooper: File exists (os error 17)");
  }, 30_000);

  it("says an interrupted question's answer didn't finish, in red, with Retry, which asks it again in place", async () => {
    const asked = gate();
    const interrupted: Ask = { id: 2, thread: 1, question: "And from the API?", finding: null, status: "interrupted", started_at: "2031-07-27T10:00:00Z" };
    const host = openReview(RUN, { asks: [answered, interrupted] }, { wait: (action) => (action === "ask" ? asked.promise : undefined), answer: (question) => `Answer to ${question}` });
    await walkthrough();
    await waitFor(() => expect(panel()).toBeInTheDocument());
    const alert = within(panel()!).getByRole("alert");
    expect(alert).toHaveTextContent("Interrupted: the answer didn't finish.");
    expect(alert.querySelector(".sc-danger")).toHaveTextContent("Interrupted: the answer didn't finish.");
    fireEvent.click(within(panel()!).getByRole("button", { name: "Retry" }));
    // Retry says it asks the moment it is pressed.
    expect(within(panel()!).getByRole("status")).toHaveTextContent(/^Asking…/);
    expect(within(panel()!).queryByRole("alert")).toBeNull();
    expect(within(panel()!).queryByRole("button", { name: "Retry" })).toBeNull();
    asked.open();
    await within(panel()!).findByText("Answer to And from the API?");
    expect(host.calls("ask")).toEqual([[RUN, "--retry", "2", "--json"]]);
    // In place: the conversation still holds its two questions, and no other conversation started.
    expect(within(panel()!).getAllByText(/^(Is the pattern right\?|And from the API\?)$/)).toHaveLength(2);
    expect(panel()).not.toHaveTextContent("Other conversations");
  }, 30_000);

  it("says Failed and why for a question whose run gives no answer, with Retry in place of the question back in the box", async () => {
    let fail = true;
    const host = openReview(RUN, {}, { askFails: () => (fail ? "the ask run exited 1 without an answer; see asks/1.*" : null), answer: (question) => `Answer to ${question}` });
    await walkthrough();
    fireEvent.click(rail());
    typeQuestion("Who calls ValidateName?");
    sendQuestion();
    await waitFor(() => expect(within(panel()!).getByRole("button", { name: "Retry" })).toBeInTheDocument());
    const failed = within(panel()!).getByRole("alert");
    expect(failed).toHaveTextContent("Failed: the ask run exited 1 without an answer; see asks/1.*");
    expect(within(panel()!).getAllByRole("alert")).toHaveLength(1);
    expect(within(panel()!).getAllByText("Who calls ValidateName?")).toHaveLength(1);
    expect(askBox()).toHaveValue("");

    // A retry that fails again says so the same way; one that answers shows the answer.
    fireEvent.click(within(panel()!).getByRole("button", { name: "Retry" }));
    await waitFor(() => expect(within(panel()!).queryByRole("status")).toBeNull());
    expect(within(panel()!).getAllByRole("alert")).toHaveLength(1);
    fail = false;
    fireEvent.click(await within(panel()!).findByRole("button", { name: "Retry" }));
    await within(panel()!).findByText("Answer to Who calls ValidateName?");
    expect(within(panel()!).queryByRole("alert")).toBeNull();
    expect(host.calls("ask")).toEqual([
      [RUN, "Who calls ValidateName?", "--json"],
      [RUN, "--retry", "1", "--json"],
      [RUN, "--retry", "1", "--json"],
    ]);
  }, 30_000);

  it("says why a retry whooper ask refuses before it starts, under the interrupted question", async () => {
    const interrupted: Ask = { id: 1, thread: 1, question: "Why 500?", finding: null, status: "interrupted", started_at: "2031-07-27T10:00:00Z" };
    openReview(RUN, { asks: [interrupted] }, { refuse: (action) => (action === "ask" ? "whooper-ask: the review is still running, in process 42; ask again once it ends" : null) });
    await walkthrough();
    await waitFor(() => expect(panel()).toBeInTheDocument());
    fireEvent.click(within(panel()!).getByRole("button", { name: "Retry" }));
    await waitFor(() => expect(within(panel()!).getAllByRole("alert")).toHaveLength(2));
    expect(panel()).toHaveTextContent("Interrupted: the answer didn't finish.");
    expect(panel()).toHaveTextContent("Failed: whooper-ask: the review is still running, in process 42; ask again once it ends");
    expect(within(panel()!).getByRole("button", { name: "Retry" })).toBeInTheDocument();
  }, 30_000);

  it("stops a question being answered with Stop beside Asking…, keeping what the agent did and the answer so far, and Retry asks it again", async () => {
    const asked = gate();
    const host = openReview(RUN, {}, { wait: (action) => (action === "ask" ? asked.promise : undefined), answer: (question) => `Answer to ${question}` });
    await walkthrough();
    fireEvent.click(rail());
    typeQuestion("Where does it read the config?");
    sendQuestion();
    await waitFor(() => expect(askBox()).toHaveAttribute("placeholder", "Ask a follow-up"));
    host.stepAsk(RUN, 1, ["Reading diff.patch"]);
    host.streamAsk(RUN, 1, "It reads");
    await waitFor(() => expect(panel()!.querySelector(".sc-streaming")).toHaveTextContent("It reads"));
    const stop = within(panel()!).getByRole("button", { name: "Stop Esc" });
    expect(follows(within(panel()!).getByRole("status"), stop)).toBe(true);

    fireEvent.click(stop);
    await within(panel()!).findByText("Stopped before the answer finished.");
    expect(within(panel()!).queryByRole("status")).toBeNull();
    expect(within(panel()!).queryByRole("alert")).toBeNull();
    expect(within(panel()!).queryByRole("button", { name: /^Stop/ })).toBeNull();
    expect(panel()!.querySelector(".sc-streaming")).toHaveTextContent("It reads");
    expect([...panel()!.querySelectorAll("[aria-label=\"What the agent did so far\"] li")].map((li) => li.textContent)).toEqual(["Reading diff.patch"]);
    expect(askBox()).toHaveValue("");

    // Retry asks it again in place, with Stop while it runs, and its answer replaces what the stop kept.
    fireEvent.click(within(panel()!).getByRole("button", { name: "Retry" }));
    await within(panel()!).findByRole("button", { name: "Stop Esc" });
    expect(panel()!.querySelector("[aria-label=\"What the agent did so far\"]")).toBeNull();
    asked.open();
    await within(panel()!).findByText("Answer to Where does it read the config?");
    expect(panel()!.querySelector(".sc-streaming")).toBeNull();
    expect(host.calls("ask")).toEqual([
      [RUN, "Where does it read the config?", "--json"],
      [RUN, "--stop", "1", "--json"],
      [RUN, "--retry", "1", "--json"],
    ]);
  }, 30_000);

  it("stops the question being answered on Esc in the panel, after Esc closed the selection bar, and Esc closes the panel once none runs", async () => {
    const asked = gate();
    const host = openReview(RUN, {}, { wait: (action) => (action === "ask" ? asked.promise : undefined) });
    await walkthrough();
    fireEvent.click(rail());
    typeQuestion("Who calls ValidateName?");
    sendQuestion();
    await within(panel()!).findByRole("button", { name: "Stop Esc" });
    // The selection bar takes the first Esc, and the question goes on.
    await select(descriptionText(), 0, 23);
    expect(bar()).toBeInTheDocument();
    fireEvent.keyDown(askBox(), { key: "Escape" });
    expect(bar()).toBeNull();
    expect(within(panel()!).getByRole("button", { name: "Stop Esc" })).toBeInTheDocument();
    expect(host.calls("ask")).toHaveLength(1);

    fireEvent.keyDown(askBox(), { key: "Escape" });
    await within(panel()!).findByText("Stopped before the answer finished.");
    expect(host.calls("ask")).toEqual([
      [RUN, "Who calls ValidateName?", "--json"],
      [RUN, "--stop", "1", "--json"],
    ]);
    fireEvent.keyDown(askBox(), { key: "Escape" });
    await waitFor(() => expect(panel()).toBeNull());
    asked.open();
  }, 30_000);
});

describe("follow-ups queued while an answer runs", () => {
  const rail = () => screen.getByRole("button", { name: "Ask · PR · A" });
  const queueButton = () => within(panel()!).getByRole("button", { name: /^Queue/ });
  const queueList = () => within(panel()!).queryByRole("region", { name: "Queued follow-ups" });
  const queuedTexts = () => [...(queueList()?.querySelectorAll(".sc-queued-text") ?? [])].map((text) => text.textContent);
  const row = (text: string) => within(queueList()!).getByRole("button", { name: text }).closest("li")!;
  /** A fake whooper ask whose each answer waits for the test: `answer(n)` lets the n-th ask (from 0) end. */
  function answers() {
    const waits: (() => void)[] = [];
    const opened = new Set<number>();
    return {
      wait: (action: string) => (action === "ask" ? new Promise<void>((resolve) => waits.push(resolve)) : undefined),
      answer: async (n: number) => {
        await waitFor(() => expect(waits.length).toBeGreaterThan(n));
        opened.add(n);
        waits[n]();
      },
    };
  }
  /** The questions the page asked, without the saves of its queue. */
  const asked = (host: ReturnType<typeof openReview>) => host.calls("ask").filter((args) => !args.includes("--queue"));
  const saves = (host: ReturnType<typeof openReview>) => host.calls("ask").filter((args) => args.includes("--queue"));

  it("queues follow-ups under the running answer and asks them one at a time, in order, as each answer ends, keeping the conversation's quote", async () => {
    const turn = answers();
    const host = openReview(RUN, {}, { wait: turn.wait, answer: (question) => `Answer to ${question}` });
    await walkthrough();
    await select(descriptionText(), 0, 23);
    press("a");
    typeQuestion("Why not keep slugify?");
    sendQuestion();
    await waitFor(() => expect(askBox()).toHaveAttribute("placeholder", "Ask a follow-up"));

    // While it answers, the box stays open and Queue puts each question in line under the answer.
    typeQuestion("And the old buckets?");
    fireEvent.click(queueButton());
    expect(askBox()).toHaveValue("");
    typeQuestion("Who calls it?");
    fireEvent.keyDown(askBox(), { key: "Enter", metaKey: true });
    expect(queueList()).toHaveTextContent("Queued · 2");
    expect(queuedTexts()).toEqual(["And the old buckets?", "Who calls it?"]);
    expect(follows(within(panel()!).getByRole("button", { name: "Stop Esc" }), queueList()!)).toBe(true);
    await waitFor(() => expect(saves(host).at(-1)).toEqual([RUN, "--queue", "1", "--queued", "And the old buckets?", "--queued", "Who calls it?", "--json"]));
    expect(asked(host)).toHaveLength(1);

    await turn.answer(0);
    await within(panel()!).findByText("Answer to Why not keep slugify?");
    await waitFor(() => expect(asked(host)).toHaveLength(2));
    expect(queuedTexts()).toEqual(["Who calls it?"]);
    await within(panel()!).findByRole("button", { name: "Stop Esc" });

    await turn.answer(1);
    await within(panel()!).findByText("Answer to And the old buckets?");
    await waitFor(() => expect(asked(host)).toHaveLength(3));
    await waitFor(() => expect(queueList()).toBeNull());
    await turn.answer(2);
    await within(panel()!).findByText("Answer to Who calls it?");

    // Each follow-up went to the conversation the quote started, which keeps the quote.
    expect(asked(host)).toEqual([
      [RUN, "Why not keep slugify?", "--quote", "Projects check their na", "--from", WHAT, "--json"],
      [RUN, "And the old buckets?", "--thread", "1", "--json"],
      [RUN, "Who calls it?", "--thread", "1", "--json"],
    ]);
    expect(panel()).toHaveTextContent(`Selected in ${WHAT}`);
    await waitFor(() => expect(saves(host).at(-1)).toEqual([RUN, "--queue", "1", "--json"]));
    // Once the last call ends, the next question asks at once again.
    await waitFor(() => expect(within(panel()!).getByRole("button", { name: /^Ask/ })).toBeInTheDocument());
  }, 30_000);

  it("pauses the queue after an answer fails, until Resume asks the next, and Clear empties it", async () => {
    const turn = answers();
    const failing = new Set(["Why 500?", "And 422?"]);
    const host = openReview(RUN, {}, { wait: turn.wait, askFails: (question) => (failing.has(question) ? "the ask run exited 1 without an answer" : null) });
    await walkthrough();
    fireEvent.click(rail());
    typeQuestion("Why 500?");
    sendQuestion();
    await waitFor(() => expect(askBox()).toHaveAttribute("placeholder", "Ask a follow-up"));
    for (const question of ["And 422?", "And 404?"]) {
      typeQuestion(question);
      fireEvent.click(queueButton());
    }

    await turn.answer(0);
    await waitFor(() => expect(queueList()).toHaveTextContent("Queue paused after a failure · Resume · Clear"));
    expect(within(panel()!).getByRole("alert")).toHaveTextContent("Failed: the ask run exited 1 without an answer");
    expect(asked(host)).toHaveLength(1);
    // A follow-up sent meanwhile waits behind the others.
    typeQuestion("And 418?");
    fireEvent.click(queueButton());
    expect(queuedTexts()).toEqual(["And 422?", "And 404?", "And 418?"]);

    fireEvent.click(within(queueList()!).getByRole("button", { name: "Resume" }));
    await waitFor(() => expect(asked(host).at(-1)).toEqual([RUN, "And 422?", "--thread", "1", "--json"]));
    expect(queueList()).not.toHaveTextContent("Queue paused");
    await turn.answer(1);
    await waitFor(() => expect(queueList()).toHaveTextContent("Queue paused after a failure"));
    expect(queuedTexts()).toEqual(["And 404?", "And 418?"]);

    fireEvent.click(within(queueList()!).getByRole("button", { name: "Clear" }));
    expect(queueList()).toBeNull();
    await waitFor(() => expect(saves(host).at(-1)).toEqual([RUN, "--queue", "1", "--json"]));
    expect(asked(host)).toHaveLength(2);
  }, 30_000);

  it("puts a follow-up whooper ask refuses before it starts back first in the queue, which says why and waits for Resume", async () => {
    const turn = answers();
    let refuse = true;
    const host = openReview(RUN, {}, {
      wait: turn.wait,
      refuse: (action, args) => (action === "ask" && refuse && args[1] === "And 422?" ? "whooper-ask: the review is still running, in process 42; ask again once it ends" : null),
      answer: (question) => `Answer to ${question}`,
    });
    await walkthrough();
    fireEvent.click(rail());
    typeQuestion("Why 500?");
    sendQuestion();
    await waitFor(() => expect(askBox()).toHaveAttribute("placeholder", "Ask a follow-up"));
    for (const question of ["And 422?", "And 404?"]) {
      typeQuestion(question);
      fireEvent.click(queueButton());
    }
    await turn.answer(0);
    await waitFor(() => expect(queueList()).toHaveTextContent("Queue paused: whooper-ask: the review is still running, in process 42; ask again once it ends · Resume · Clear"));
    expect(queuedTexts()).toEqual(["And 422?", "And 404?"]);
    await waitFor(() => expect(saves(host).at(-1)).toEqual([RUN, "--queue", "1", "--queued", "And 422?", "--queued", "And 404?", "--json"]));

    refuse = false;
    fireEvent.click(within(queueList()!).getByRole("button", { name: "Resume" }));
    await waitFor(() => expect(asked(host).at(-1)).toEqual([RUN, "And 422?", "--thread", "1", "--json"]));
    await turn.answer(1);
    await waitFor(() => expect(asked(host).at(-1)).toEqual([RUN, "And 404?", "--thread", "1", "--json"]));
    await turn.answer(2);
    await within(panel()!).findByText("Answer to And 404?");
  }, 30_000);

  it("removes and edits queued follow-ups, ↑ in the empty box edits the last, and Send now stops the answer, keeping its answer so far, and asks that one next", async () => {
    const turn = answers();
    const host = openReview(RUN, {}, { wait: turn.wait, answer: (question) => `Answer to ${question}` });
    await walkthrough();
    fireEvent.click(rail());
    typeQuestion("Where does it read the config?");
    sendQuestion();
    await waitFor(() => expect(askBox()).toHaveAttribute("placeholder", "Ask a follow-up"));
    host.streamAsk(RUN, 1, "It reads");
    await waitFor(() => expect(panel()!.querySelector(".sc-streaming")).toHaveTextContent("It reads"));
    for (const question of ["First?", "Second?", "Third?"]) {
      typeQuestion(question);
      fireEvent.click(queueButton());
    }

    fireEvent.click(within(row("Second?")).getByRole("button", { name: "Remove" }));
    expect(queuedTexts()).toEqual(["First?", "Third?"]);

    // A click on a question shows it whole.
    const text = within(queueList()!).getByRole("button", { name: "Third?" });
    expect(text).toHaveAttribute("aria-expanded", "false");
    fireEvent.click(text);
    expect(text).toHaveAttribute("aria-expanded", "true");

    fireEvent.click(within(row("Third?")).getByRole("button", { name: "Edit" }));
    const editor = within(queueList()!).getByRole("textbox", { name: "Queued follow-up" });
    expect(editor).toHaveValue("Third?");
    fireEvent.input(editor, { target: { value: "Third, reworded?" } });
    fireEvent.keyDown(editor, { key: "Enter", metaKey: true });
    expect(queuedTexts()).toEqual(["First?", "Third, reworded?"]);

    // ↑ in the empty box opens the last one's editor; Esc closes it and leaves the answer running.
    fireEvent.keyDown(askBox(), { key: "ArrowUp" });
    const again = within(queueList()!).getByRole("textbox", { name: "Queued follow-up" });
    expect(again).toHaveValue("Third, reworded?");
    fireEvent.keyDown(again, { key: "Escape" });
    expect(within(queueList()!).queryByRole("textbox")).toBeNull();
    expect(within(panel()!).getByRole("button", { name: "Stop Esc" })).toBeInTheDocument();
    await waitFor(() => expect(saves(host).at(-1)).toEqual([RUN, "--queue", "1", "--queued", "First?", "--queued", "Third, reworded?", "--json"]));

    fireEvent.click(within(row("Third, reworded?")).getByRole("button", { name: "Send now" }));
    await within(panel()!).findByText("Stopped before the answer finished.");
    expect(panel()!.querySelector(".sc-streaming")).toHaveTextContent("It reads");
    await waitFor(() => expect(asked(host).at(-1)).toEqual([RUN, "Third, reworded?", "--thread", "1", "--json"]));
    expect(queuedTexts()).toEqual(["First?"]);
    await turn.answer(1);
    await waitFor(() => expect(asked(host).at(-1)).toEqual([RUN, "First?", "--thread", "1", "--json"]));
    await turn.answer(2);
    await within(panel()!).findByText("Answer to First?");
    expect(asked(host)).toEqual([
      [RUN, "Where does it read the config?", "--json"],
      [RUN, "--stop", "1", "--json"],
      [RUN, "Third, reworded?", "--thread", "1", "--json"],
      [RUN, "First?", "--thread", "1", "--json"],
    ]);
  }, 30_000);

  it("pauses the queue when Stop ends the answer, so Esc stops one answer, until Resume asks the next", async () => {
    const turn = answers();
    const host = openReview(RUN, {}, { wait: turn.wait, answer: (question) => `Answer to ${question}` });
    await walkthrough();
    fireEvent.click(rail());
    typeQuestion("Where does it read the config?");
    sendQuestion();
    await waitFor(() => expect(askBox()).toHaveAttribute("placeholder", "Ask a follow-up"));
    for (const question of ["First?", "Second?"]) {
      typeQuestion(question);
      fireEvent.click(queueButton());
    }

    fireEvent.click(within(panel()!).getByRole("button", { name: "Stop Esc" }));
    await within(panel()!).findByText("Stopped before the answer finished.");
    await waitFor(() => expect(queueList()).toHaveTextContent("Queue paused: you stopped the answer · Resume · Clear"));
    expect(asked(host)).toEqual([
      [RUN, "Where does it read the config?", "--json"],
      [RUN, "--stop", "1", "--json"],
    ]);

    fireEvent.click(within(queueList()!).getByRole("button", { name: "Resume" }));
    await waitFor(() => expect(asked(host).at(-1)).toEqual([RUN, "First?", "--thread", "1", "--json"]));
    await turn.answer(1);
    await waitFor(() => expect(asked(host).at(-1)).toEqual([RUN, "Second?", "--thread", "1", "--json"]));
  }, 30_000);

  it("keeps the queue when the panel folds and while another page shows, where the next one still goes once the answer ends", async () => {
    const turn = answers();
    const host = openReview(RUN, {}, { wait: turn.wait, answer: (question) => `Answer to ${question}` });
    await walkthrough();
    fireEvent.click(rail());
    typeQuestion("Who calls ValidateName?");
    sendQuestion();
    await waitFor(() => expect(askBox()).toHaveAttribute("placeholder", "Ask a follow-up"));
    for (const question of ["And from the API?", "And from the CLI?"]) {
      typeQuestion(question);
      fireEvent.click(queueButton());
    }
    fireEvent.click(within(panel()!).getByRole("button", { name: "Fold the Ask panel" }));
    expect(panel()).toBeNull();
    fireEvent.click(rail());
    expect(queuedTexts()).toEqual(["And from the API?", "And from the CLI?"]);

    host.open("/");
    await waitFor(() => expect(screen.queryByRole("button", { name: "Ask · PR · A" })).toBeNull());
    await turn.answer(0);
    await waitFor(() => expect(asked(host).at(-1)).toEqual([RUN, "And from the API?", "--thread", "1", "--json"]));
    await turn.answer(1);
    await waitFor(() => expect(asked(host).at(-1)).toEqual([RUN, "And from the CLI?", "--thread", "1", "--json"]));

    host.open(`/reviews/${RUN}`);
    await walkthrough();
    await waitFor(() => expect(panel()).toHaveTextContent("Answer to And from the API?"));
    expect(queueList()).toBeNull();
    await turn.answer(2);
    await within(panel()!).findByText("Answer to And from the CLI?");
  }, 30_000);

  it("holds a queued follow-up whose editor is open when the answer ends, and asks it as saved", async () => {
    const turn = answers();
    const host = openReview(RUN, {}, { wait: turn.wait, answer: (question) => `Answer to ${question}` });
    await walkthrough();
    fireEvent.click(rail());
    typeQuestion("Who calls ValidateName?");
    sendQuestion();
    await waitFor(() => expect(askBox()).toHaveAttribute("placeholder", "Ask a follow-up"));
    typeQuestion("And from the API?");
    fireEvent.click(queueButton());
    fireEvent.click(within(row("And from the API?")).getByRole("button", { name: "Edit" }));
    await turn.answer(0);
    await within(panel()!).findByText("Answer to Who calls ValidateName?");
    await new Promise((resolve) => setTimeout(resolve, 100));
    expect(asked(host)).toHaveLength(1);
    const editor = within(queueList()!).getByRole("textbox", { name: "Queued follow-up" });
    fireEvent.input(editor, { target: { value: "And from the CLI?" } });
    // Another follow-up queued meanwhile leaves the open editor and its text as they are.
    typeQuestion("And from the tests?");
    fireEvent.click(queueButton());
    await waitFor(() => expect(saves(host).at(-1)).toEqual([RUN, "--queue", "1", "--queued", "And from the API?", "--queued", "And from the tests?", "--json"]));
    expect(within(queueList()!).getByRole("textbox", { name: "Queued follow-up" })).toBe(editor);
    expect(editor).toHaveValue("And from the CLI?");
    fireEvent.click(within(queueList()!).getByRole("button", { name: /^Save/ }));
    await waitFor(() => expect(asked(host).at(-1)).toEqual([RUN, "And from the CLI?", "--thread", "1", "--json"]));
    await turn.answer(1);
    await waitFor(() => expect(asked(host).at(-1)).toEqual([RUN, "And from the tests?", "--thread", "1", "--json"]));
    await turn.answer(2);
    await within(panel()!).findByText("Answer to And from the tests?");
  }, 30_000);

  it("shows the queue whooper show lists after a reload, paused under an interrupted answer, and Resume asks it", async () => {
    const answered: Ask = { id: 1, thread: 1, question: "Is the pattern right?", finding: null, quote: null, from: null, answer: "It allows a--b.", status: "answered" };
    const interrupted: Ask = { id: 2, thread: 1, question: "And from the API?", finding: null, status: "interrupted", started_at: "2031-07-27T10:00:00Z" };
    const host = openReview(RUN, { asks: [answered, interrupted], ask_queue: { "1": ["And from the CLI?"] } }, { answer: (question) => `Answer to ${question}` });
    await walkthrough();
    await waitFor(() => expect(panel()).toBeInTheDocument());
    expect(queuedTexts()).toEqual(["And from the CLI?"]);
    expect(queueList()).toHaveTextContent("Queue paused after a failure");
    expect(asked(host)).toEqual([]);
    fireEvent.click(within(queueList()!).getByRole("button", { name: "Resume" }));
    await within(panel()!).findByText("Answer to And from the CLI?");
    expect(asked(host)).toEqual([[RUN, "And from the CLI?", "--thread", "1", "--json"]]);
    expect(saves(host)).toEqual([[RUN, "--queue", "1", "--json"]]);
  }, 30_000);
});
