import { screen, waitFor, within } from "@testing-library/dom";
import { afterEach, describe, expect, it } from "vitest";
import { NAME_RUN } from "./fixtures";
import { renderWithFakeHost } from "./test/connect";
import { noReads, pause, RUN, typeWhileChanging, unshown } from "./test/typing";
import { fireEvent, openReview, press, SLOW, walkthrough } from "./test/review";

// Running reviews rewrite their logs, transcripts, and scratch files several times a second, and
// Prompting Time says which files changed: typing in any box keeps its text, caret, selection, and
// focus (src/test/typing.ts). The tests are in several files so Vitest runs their waits side by
// side. The Diff's draft editor, through files changing, is checked in WebKit (scripts/check-webkit.mjs).

afterEach(() => document.getSelection()?.removeAllRanges());

describe("typing while running reviews change their files", () => {
  it("keeps the Comment box at a selection, the Ask panel's question, and its follow-up as typed", async () => {
    const host = openReview(NAME_RUN, {}, { answer: () => "It allows a--b." });
    await walkthrough();
    const words = document.createTreeWalker(screen.getByRole("region", { name: "Description" }).querySelector("p")!, NodeFilter.SHOW_TEXT).nextNode()!;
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
    // The page reads the review's chats again as the chat's host writes it.
    await pause(800);
    // The conversation's own box takes the follow-up.
    const followUp = within(panel).getByRole("textbox") as HTMLTextAreaElement;
    expect(await typeWhileChanging(host, followUp, unshown(NAME_RUN))).toEqual(noReads);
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
