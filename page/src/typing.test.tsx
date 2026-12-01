import { screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { afterEach, describe, expect, it } from "vitest";
import { NAME_RUN, RETRY_RUN, reviewRecords } from "./fixtures";
import type { FakeHostOptions } from "./fakeHost";
import type { Shown } from "./protocol";
import { renderWithFakeHost } from "./test/connect";
import { enabled, fireEvent, openReview, press, SLOW, walkthrough } from "./test/review";

// Running reviews rewrite their logs, transcripts, and scratch files several times a second, and
// Prompting Time says which files changed. The page reads nothing again for files no view shows, and
// a re-read that does arrive while the user types waits until the focus leaves the box, so typing in
// any box keeps its text, caret, selection, and focus.

const RUN = "20310727T010246Z-101";
/** Another review, running. */
const OTHER = "20310727T030000Z-150";
/** Batches of files a running review changes that no view shows, the open review's own logs among them. */
const unshown = (open: string): string[][] => [
  [`runs/${OTHER}/stdout.log`, `runs/${OTHER}/transcript.json`],
  [`runs/${OTHER}/tmp/go-build1/b001/_pkg_.a`, `runs/${open}/stderr.log`, `locks/example-org-widgets-150/work/clone/x.go`],
  [`runs/${OTHER}/log.md`, `runs/${OTHER}/asks/2.transcript.jsonl`, `runs/${OTHER}/head/main.go`, `runs/${OTHER}/setup.log`],
];
/** What the page reads; none of it changes anything, so a call of one is a read. */
const READS = ["status", "reviews", "show-review", "draft", "get-settings"];

type Host = ReturnType<typeof renderWithFakeHost>;
type Box = HTMLInputElement | HTMLTextAreaElement;

const pause = async (ms: number) => {
  await new Promise((resolve) => setTimeout(resolve, ms));
  flush();
};
const reads = (host: Host) => READS.map((action) => host.calls(action).filter((args) => action !== "draft" || args.length === 1).length);

/**
 * Types into box at its caret, a character each 500 ms, while the host says each batch of files
 * changed, and checks after each that the box kept the focus, its text, and the caret, then that it
 * keeps a selection too. Resolves with the reads the page made meanwhile.
 */
async function typeWhileChanging(host: Host, box: Box, batches: string[][]) {
  box.focus();
  fireEvent.input(box, { target: { value: `ab${box.value}` } });
  box.setSelectionRange(1, 1);
  const before = reads(host);
  for (const files of batches) {
    const at = box.selectionStart!;
    const typed = `${box.value.slice(0, at)}x${box.value.slice(at)}`;
    fireEvent.input(box, { target: { value: typed } });
    box.setSelectionRange(at + 1, at + 1);
    host.changed(files);
    await pause(500);
    expect(document.activeElement).toBe(box);
    expect(box.isConnected).toBe(true);
    expect(box.value).toBe(typed);
    expect([box.selectionStart, box.selectionEnd]).toEqual([at + 1, at + 1]);
  }
  box.setSelectionRange(1, 4);
  host.changed(batches[0]);
  await pause(500);
  expect(document.activeElement).toBe(box);
  expect([box.selectionStart, box.selectionEnd]).toEqual([1, 4]);
  return reads(host).map((count, index) => count - before[index]);
}

const noReads = READS.map(() => 0);
const thread = (place: string) => screen.findByRole("region", { name: `Draft comment on ${place}` }, SLOW);
const editor = (card: HTMLElement) => {
  fireEvent.click(within(card).getByRole("button", { name: "Edit" }));
  return within(card).getByRole("textbox", { name: "Comment" }) as HTMLTextAreaElement;
};

afterEach(() => document.getSelection()?.removeAllRanges());

describe("typing while running reviews change their files", () => {
  it("keeps the Diff's draft editor as typed, and reads nothing again", async () => {
    const host = renderWithFakeHost({ openOnReady: `/reviews/${RUN}` });
    const box = editor(await thread("config_test.go:18"));
    expect(await typeWhileChanging(host, box, unshown(RUN))).toEqual(noReads);
  }, 30_000);

  it("keeps the walkthrough's draft editor as typed", async () => {
    const host = openReview(RETRY_RUN);
    await walkthrough();
    // The comment's card under its line in the code, not the one at its place in Places to look.
    const card = await waitFor(() => {
      const found = screen.getAllByRole("region", { name: "Draft comment on retry.rs:7" }).find((region) => !region.closest('[data-part="places"]'));
      expect(found).toBeDefined();
      return found!;
    }, SLOW);
    // Pierre draws the code again once it highlights it, before the user would open an editor.
    await waitFor(() => expect(document.querySelector("diffs-container")?.shadowRoot?.querySelector("[data-line]")).toBeTruthy(), SLOW);
    await pause(1000);
    const box = editor(card);
    expect(await typeWhileChanging(host, box, unshown(RETRY_RUN))).toEqual(noReads);
  }, 30_000);

  it("keeps Places to look's Comment here editor as typed, through a change to the drafts from elsewhere", async () => {
    const host = openReview(RETRY_RUN);
    await walkthrough();
    await waitFor(() => expect(document.querySelector(".place-code diffs-container")?.shadowRoot?.querySelector("[data-line]")).toBeTruthy(), SLOW);
    press("j");
    fireEvent.click(within(screen.getByRole("tabpanel")).getByRole("button", { name: "Comment here" }));
    const box = within(screen.getByRole("tabpanel")).getByRole("textbox", { name: "Comment" }) as HTMLTextAreaElement;
    await pause(1000);
    expect(await typeWhileChanging(host, box, unshown(RETRY_RUN))).toEqual(noReads);
    const typed = box.value;
    host.changeFromElsewhere(RETRY_RUN, "message", "From a terminal");
    await pause(500);
    expect(box.isConnected).toBe(true);
    expect(document.activeElement).toBe(box);
    expect(box.value).toBe(typed);
  }, 30_000);

  it("keeps the review's message as typed", async () => {
    const host = renderWithFakeHost({ openOnReady: `/reviews/${RUN}` });
    await thread("config_test.go:18");
    const box = within(screen.getByRole("region", { name: "Submit review" })).getByRole("textbox", { name: "Review message" }) as HTMLInputElement;
    expect(await typeWhileChanging(host, box, unshown(RUN))).toEqual(noReads);
  }, 30_000);

  it("keeps the Comment box at a selection, the Ask panel's question, and its follow-up as typed", async () => {
    const host = openReview(NAME_RUN, {}, { answer: () => "It allows a--b." });
    await walkthrough();
    const words = document.createTreeWalker(screen.getByRole("region", { name: "What this PR does" }).querySelector("p")!, NodeFilter.SHOW_TEXT).nextNode()!;
    const range = document.createRange();
    range.setStart(words, 0);
    range.setEnd(words, 12);
    document.getSelection()!.addRange(range);
    fireEvent.mouseUp(words.parentElement!);
    await pause(0);
    press("c");
    const comment = within(screen.getByRole("dialog", { name: "Add to the review's message" })).getByRole("textbox", { name: "Comment" }) as HTMLTextAreaElement;
    expect(await typeWhileChanging(host, comment, unshown(NAME_RUN))).toEqual(noReads);
    press("Escape");

    press("a");
    const panel = screen.getByRole("complementary", { name: "Ask about this PR" });
    const question = within(panel).getByRole("textbox", { name: "Question" }) as HTMLTextAreaElement;
    expect(await typeWhileChanging(host, question, unshown(NAME_RUN))).toEqual(noReads);
    fireEvent.click(within(panel).getByRole("button", { name: /^Ask/ }));
    await within(panel).findByText("It allows a--b.");
    // The page reads the review again for the ask's record, which whooper ask writes as it starts and ends.
    await pause(800);
    expect(question).toHaveAttribute("placeholder", "Ask a follow-up");
    expect(await typeWhileChanging(host, question, unshown(NAME_RUN))).toEqual(noReads);
  }, 30_000);

  it("keeps the Diff's draft editor and the Ask panel's follow-up as typed while an answer streams in, which shows at once", async () => {
    const asking = { id: 1, thread: 1, question: "Why?", finding: null, status: "asking" as const, started_at: new Date().toISOString() };
    const host = openReview(RUN, { asks: [asking] });
    const card = await thread("config_test.go:18");
    const panel = await screen.findByRole("complementary", { name: "Ask about this PR" });
    const follow = within(panel).getByRole("textbox", { name: "Question" }) as HTMLTextAreaElement;
    const texts = ["It reads", "It reads the", "It reads the config", "It reads the config and", "It reads the config and the env", "It reads the config and the env."];
    for (const [round, box] of [editor(card), follow].entries()) {
      box.focus();
      fireEvent.input(box, { target: { value: "ab" } });
      const before = host.calls("show-review").filter((args) => args.length === 1).length;
      for (const [n, so_far] of texts.slice(round * 3, round * 3 + 3).entries()) {
        const typed = `a${"x".repeat(n + 1)}b`;
        fireEvent.input(box, { target: { value: typed } });
        box.setSelectionRange(n + 2, n + 2);
        host.streamAsk(RUN, 1, so_far);
        await pause(500);
        expect(panel.querySelector(".ask-partial")?.textContent).toBe(so_far);
        expect(document.activeElement).toBe(box);
        expect(box.isConnected).toBe(true);
        expect(box.value).toBe(typed);
        expect([box.selectionStart, box.selectionEnd]).toEqual([n + 2, n + 2]);
      }
      // Only the asks were read: the review's read would wait for the focus to leave the box.
      expect(host.calls("show-review").filter((args) => args.length === 1).length).toBe(before);
    }
  }, 30_000);

  it("keeps the Reviews tab's Request a review box as typed", async () => {
    const host = renderWithFakeHost({ openOnReady: "/" });
    fireEvent.click(await screen.findByRole("button", { name: "Request a review" }, SLOW));
    const box = within(screen.getByRole("region", { name: "Request a review" })).getByRole("textbox", { name: "Pull requests to review" }) as HTMLInputElement;
    expect(await typeWhileChanging(host, box, unshown(RUN))).toEqual(noReads);
  }, 30_000);

  it("keeps a settings field as typed", async () => {
    const host = renderWithFakeHost({ openOnReady: "/settings" });
    const box = (await screen.findByLabelText("Review skills", {}, SLOW)) as HTMLInputElement;
    await waitFor(() => expect(box.value).not.toBe(""));
    expect(await typeWhileChanging(host, box, unshown(RUN))).toEqual(noReads);
  }, 30_000);
});

describe("a re-read while the user types", () => {
  it("waits until the focus leaves the box, then draws what changed, and the editor keeps its text", async () => {
    const host = renderWithFakeHost({ openOnReady: `/reviews/${RUN}` });
    const card = await thread("config_test.go:18");
    const box = editor(card);
    // A comment from a terminal on another line of the same file, which draws the file again, and
    // a change Prompting Time could not list: both read again, and neither shows while the user types.
    host.changeFromElsewhere(RUN, "add", "internal/cacheconfig/config_test.go", "RIGHT", "45", "From a terminal");
    const typed = await typeWhileChanging(host, box, [[`runs/${RUN}/drafts.json`], null as never, [`runs/${OTHER}/stdout.log`]]);
    expect(typed[READS.indexOf("show-review")]).toBeGreaterThan(0);
    expect(screen.queryByRole("region", { name: "Draft comment on config_test.go:45" })).toBeNull();

    const value = box.value;
    box.blur();
    expect(await thread("config_test.go:45")).toBeInTheDocument();
    expect(box.value).toBe(value);
  }, 30_000);

  it("says the comment being edited changed elsewhere, and Reload takes its new text", async () => {
    const host = renderWithFakeHost({ openOnReady: `/reviews/${RUN}` });
    const card = await thread("config_test.go:18");
    const box = editor(card);
    fireEvent.input(box, { target: { value: "My words" } });
    await new Promise((resolve) => requestAnimationFrame(resolve));
    box.blur();
    host.changeFromElsewhere(RUN, "text", "1", "A terminal's words");
    const note = await within(card).findByRole("status");
    expect(note).toHaveTextContent("Changed elsewhere · Reload");
    expect(box.value).toBe("My words");
    fireEvent.click(within(note).getByRole("button", { name: "Reload" }));
    expect(box.value).toBe("A terminal's words");
    expect(within(card).queryByText(/Changed elsewhere/)).toBeNull();

    // The user's own save is no change from elsewhere.
    fireEvent.input(box, { target: { value: "Saved words" } });
    fireEvent.click(within(card).getByRole("button", { name: "Save" }));
    await within(card).findByText("Saved.");
    expect(within(card).queryByText(/Changed elsewhere/)).toBeNull();
  }, 30_000);
});

describe("a re-read that brings new data", () => {
  it("keeps the editor of a comment on a line the diff doesn't show, with what the user typed", async () => {
    // Finding 2 moved to line 30 of config_test.go, which the PR leaves alone.
    const findings = reviewRecords().find((record) => record.run_id === RUN)!.findings!;
    const moved = { ...findings, findings: findings.findings.map((f) => (f.id === "2" ? { ...f, line: 30, in_diff: false } : f)) };
    const shown: Record<string, Partial<Shown>> = { [RUN]: { findings: moved } };
    const host = renderWithFakeHost({ openOnReady: `/reviews/${RUN}`, shown });
    const card = await thread("config_test.go:30");
    fireEvent.click(within(card).getByRole("button", { name: "Include" }));
    fireEvent.click(await enabled(() => within(card).getByRole("button", { name: "Edit" })));
    const box = within(card).getByRole("textbox", { name: "Comment" }) as HTMLTextAreaElement;
    fireEvent.input(box, { target: { value: "Half-typed" } });
    await new Promise((resolve) => requestAnimationFrame(resolve));
    box.blur();

    shown[RUN] = { findings: { ...moved, approval: { ...moved.approval, reason: "Read again." } } };
    host.changed([`runs/${RUN}/findings.json`]);
    await waitFor(() => expect(host.calls("show-review")).toHaveLength(2));
    await pause(100);
    expect(card.isConnected).toBe(true);
    expect(box.isConnected).toBe(true);
    expect(box.value).toBe("Half-typed");
  }, 30_000);
});

describe("a re-read that changes the status", () => {
  it("keeps the lists' rows and where they are scrolled", async () => {
    const options: FakeHostOptions = {};
    const host = renderWithFakeHost({ ...options, openOnReady: "/" });
    await screen.findByRole("list", { name: "Ready to approve" }, SLOW);
    const rows = [...document.querySelectorAll(".w-tab-body li")];
    const scroller = document.querySelector<HTMLElement>(".w-tab-body")!;
    scroller.scrollTop = 120;
    for (const next of ["2031-07-27T16:00:00-07:00", "2031-07-27T16:15:00-07:00"]) {
      options.status = { next_round: next };
      host.changed([`runs/${OTHER}/findings.json`]);
      await pause(100);
    }
    expect(rows.every((row) => row.isConnected)).toBe(true);
    expect(scroller.scrollTop).toBe(120);
  }, 30_000);

  it("keeps the walkthrough's parts and the Ask panel's answers, and where they are scrolled", async () => {
    const options: FakeHostOptions = { answer: () => "It allows a--b.", shown: { [NAME_RUN]: {} } };
    const host = openReview(NAME_RUN, {}, options);
    await walkthrough();
    press("a");
    const panel = screen.getByRole("complementary", { name: "Ask about this PR" });
    fireEvent.input(within(panel).getByRole("textbox", { name: "Question" }), { target: { value: "Why?" } });
    fireEvent.click(within(panel).getByRole("button", { name: /^Ask/ }));
    await within(panel).findByText("It allows a--b.");
    await pause(800);
    const answer = within(panel).getByText("It allows a--b.");
    const body = panel.querySelector<HTMLElement>(".ask-panel-body")!;
    body.scrollTop = 40;
    const parts = [...document.querySelectorAll(".w-page-content section, .w-page-content li")];
    expect(parts.length).toBeGreaterThan(3);
    (document.activeElement as HTMLElement | null)?.blur();
    // Something the review shows changes, so the page takes the new read, with new objects for the same asks.
    options.shown![NAME_RUN] = { co_change: [{ path: "internal/projects/slug.go", partner: "internal/projects/name.go", ratio: 0.8, commits: 4 }] };
    host.changed(null);
    await waitFor(() => expect(host.calls("show-review").length).toBeGreaterThan(1));
    await pause(100);
    expect(await screen.findByText(/slug\.go/)).toBeInTheDocument();
    expect(answer.isConnected).toBe(true);
    expect(body.scrollTop).toBe(40);
    expect(parts.every((part) => part.isConnected)).toBe(true);
  }, 30_000);
});
