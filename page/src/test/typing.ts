import { screen, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { expect } from "vitest";
import { renderWithFakeHost } from "./connect";
import { fireEvent, SLOW } from "./review";

// Running reviews rewrite their logs, transcripts, and scratch files several times a second, and
// Prompting Time says which files changed. The page reads nothing again for files no view shows, and
// a re-read that does arrive while the user types waits until the focus leaves the box, so typing in
// any box keeps its text, caret, selection, and focus.

export const RUN = "20310727T010246Z-101";
/** Another review, running. */
export const OTHER = "20310727T030000Z-150";
/** Batches of files a running review changes that no view shows, the open review's own logs among them. */
export const unshown = (open: string): string[][] => [
  [`runs/${OTHER}/stdout.log`, `runs/${OTHER}/transcript.json`],
  [`runs/${OTHER}/tmp/go-build1/b001/_pkg_.a`, `runs/${open}/stderr.log`, `locks/example-org-widgets-150/work/clone/x.go`],
  [`runs/${OTHER}/log.md`, `runs/${OTHER}/asks/2.transcript.jsonl`, `runs/${OTHER}/head/main.go`, `runs/${OTHER}/setup.log`],
];
/** What the page reads; none of it changes anything, so a call of one is a read. */
export const READS = ["status", "reviews", "show-review", "draft", "get-settings"];

export type Host = ReturnType<typeof renderWithFakeHost>;
export type Box = HTMLInputElement | HTMLTextAreaElement;

export const pause = async (ms: number) => {
  await new Promise((resolve) => setTimeout(resolve, ms));
  flush();
};
export const reads = (host: Host) => READS.map((action) => host.calls(action).filter((args) => action !== "draft" || args.length === 1).length);

/**
 * Types into box at its caret, a character each 500 ms, while the host says each batch of files
 * changed, and checks after each that the box kept the focus, its text, and the caret, then that it
 * keeps a selection too. Resolves with the reads the page made meanwhile.
 */
export async function typeWhileChanging(host: Host, box: Box, batches: string[][]) {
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

export const noReads = READS.map(() => 0);
export const thread = (place: string) => screen.findByRole("region", { name: `Draft comment on ${place}` }, SLOW);
export const editor = (card: HTMLElement) => {
  fireEvent.click(within(card).getByRole("button", { name: "Edit" }));
  return within(card).getByRole("textbox", { name: "Comment" }) as HTMLTextAreaElement;
};


