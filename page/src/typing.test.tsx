import { screen, waitFor, within } from "@testing-library/dom";
import { afterEach, describe, expect, it } from "vitest";
import { RETRY_RUN } from "./fixtures";
import type { AskChat } from "./protocol";
import { renderWithFakeHost } from "./test/connect";
import { editor, noReads, pause, RUN, thread, typeWhileChanging, unshown } from "./test/typing";
import { fireEvent, openReview, press, SLOW, walkthrough } from "./test/review";

// Running reviews rewrite their logs, transcripts, and scratch files several times a second, and
// Prompting Time says which files changed: typing in any box keeps its text, caret, selection, and
// focus (src/test/typing.ts). The tests are in several files so Vitest runs their waits side by
// side. The Diff's draft editor, through files changing, is checked in WebKit (scripts/check-webkit.mjs).

afterEach(() => document.getSelection()?.removeAllRanges());

describe("typing while running reviews change their files", () => {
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

  it("keeps the Diff's draft editor and the Ask panel's follow-up as typed while an answer streams in, which shows at once", async () => {
    const id = "a".repeat(32);
    const asking: AskChat = {
      id,
      run_id: RUN,
      agent: "claude",
      choice: { ai: "claude" },
      level: "auto",
      place: "mac",
      quote: null,
      from: null,
      finding: null,
      started_at: new Date().toISOString(),
      context: null,
      chat: { format: 1, id, status: "running", items: [{ kind: "user", id: "u", text: "Why?", at: 0 }], queue: [], queue_held: false, context: null, first_seq: 0, has_older: false, has_newer: false, total: 1 },
    };
    const host = openReview(RUN, { chats: [asking] });
    const card = await thread("config_test.go:18");
    const panel = await screen.findByRole("complementary", { name: "Ask about this PR" });
    const follow = within(panel).getByRole("textbox") as HTMLTextAreaElement;
    const texts = ["It reads", "It reads the", "It reads the config", "It reads the config and", "It reads the config and the env", "It reads the config and the env."];
    for (const [round, box] of [editor(card), follow].entries()) {
      box.focus();
      fireEvent.input(box, { target: { value: "ab" } });
      const before = host.reviewCalls().filter((args) => args.length === 1).length;
      for (const [n, so_far] of texts.slice(round * 3, round * 3 + 3).entries()) {
        const typed = `a${"x".repeat(n + 1)}b`;
        fireEvent.input(box, { target: { value: typed } });
        box.setSelectionRange(n + 2, n + 2);
        host.streamChat(RUN, id, so_far);
        await pause(500);
        expect(panel.querySelector(".sc-streaming")?.textContent).toBe(so_far);
        expect(document.activeElement).toBe(box);
        expect(box.isConnected).toBe(true);
        expect(box.value).toBe(typed);
        expect([box.selectionStart, box.selectionEnd]).toEqual([n + 2, n + 2]);
      }
      // Only the chats were read: the review's read would wait for the focus to leave the box.
      expect(host.reviewCalls().filter((args) => args.length === 1).length).toBe(before);
    }
  }, 30_000);
});
