import { screen, waitFor, within } from "@testing-library/dom";
import { afterEach, describe, expect, it } from "vitest";
import { NAME_RUN, reviewRecords } from "./fixtures";
import type { FakeHostOptions } from "./fakeHost";
import type { Shown } from "./protocol";
import { renderWithFakeHost } from "./test/connect";
import { editor, OTHER, pause, READS, RUN, thread, typeWhileChanging, unshown } from "./test/typing";
import { enabled, fireEvent, openReview, press, SLOW, walkthrough } from "./test/review";
import { findStatus } from "./test/status";

// Running reviews rewrite their logs, transcripts, and scratch files several times a second, and
// Prompting Time says which files changed: typing in any box keeps its text, caret, selection, and
// focus (src/test/typing.ts). The tests are in several files so Vitest runs their waits side by
// side. The Diff's draft editor, through files changing, is checked in WebKit (scripts/check-webkit.mjs).

afterEach(() => document.getSelection()?.removeAllRanges());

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

  it("reads the drafts and the lists for a change of the drafts, a terminal's or the page's own save, but not the review or its versions", async () => {
    const host = renderWithFakeHost({ openOnReady: `/reviews/${RUN}` });
    const card = await thread("config_test.go:18");
    const box = editor(card);
    await waitFor(() => expect(host.calls("show-review").length).toBeGreaterThanOrEqual(2));
    await pause(500);
    const shows = host.calls("show-review").length;
    // A terminal adds a comment, and wooper draft writes drafts.json through a file it renames into place.
    host.changeFromElsewhere(RUN, "add", "internal/cacheconfig/config_test.go", "RIGHT", "45", "From a terminal");
    const drafts = [`runs/${RUN}/drafts.json`, `runs/${RUN}/.drafts.json.Ab12Cd`];
    const typed = await typeWhileChanging(host, box, [drafts, ...unshown(RUN), drafts]);
    expect(typed[READS.indexOf("draft")]).toBeGreaterThan(0);
    expect(typed[READS.indexOf("status")]).toBeGreaterThan(0);
    expect(typed[READS.indexOf("show-review")]).toBe(0);

    // The page's own save says drafts.json changed too.
    fireEvent.click(within(card).getByRole("button", { name: "Save" }));
    await within(card).findByText("Saved.");
    await pause(800);
    expect(host.calls("show-review").slice(shows)).toEqual([]);
  }, 30_000);

  it("says the comment being edited changed elsewhere, and Reload takes its new text", async () => {
    const host = renderWithFakeHost({ openOnReady: `/reviews/${RUN}` });
    const card = await thread("config_test.go:18");
    const box = editor(card);
    fireEvent.input(box, { target: { value: "My words" } });
    await new Promise((resolve) => requestAnimationFrame(resolve));
    box.blur();
    host.changeFromElsewhere(RUN, "text", "1", "A terminal's words");
    const note = await findStatus(card);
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
    await waitFor(() => expect(host.reviewCalls()).toHaveLength(2));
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
    const body = panel.querySelector<HTMLElement>(".sc-thread-scroll")!;
    body.scrollTop = 40;
    const parts = [...document.querySelectorAll(".w-page-content section, .w-page-content li")];
    expect(parts.length).toBeGreaterThan(3);
    (document.activeElement as HTMLElement | null)?.blur();
    // Something the review shows changes, so the page takes the new read, with new objects for the same asks.
    options.shown![NAME_RUN] = { co_change: [{ path: "internal/projects/slug.go", partner: "internal/projects/name.go", ratio: 0.8, commits: 4 }] };
    host.changed(null);
    await waitFor(() => expect(host.reviewCalls().length).toBeGreaterThan(1));
    await pause(100);
    expect(await screen.findByText(/slug\.go/)).toBeInTheDocument();
    expect(answer.isConnected).toBe(true);
    expect(body.scrollTop).toBe(40);
    expect(parts.every((part) => part.isConnected)).toBe(true);
  }, 30_000);
});
