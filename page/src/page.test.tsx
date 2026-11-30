import { fireEvent as dom, screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { describe, expect, it, vi } from "vitest";
import { reviewRecords, ORDERS_PATCH, status } from "./fixtures";
import type { FindingsResult } from "./protocol";
import { renderWithFakeHost } from "./test/connect";

const RUN = "20310727T010246Z-101";

// Solid applies updates in a microtask, so each event is followed by flush() to see its effect.
const fireEvent = {
  click: (element: Element) => (dom.click(element), flush()),
  input: (element: Element, init: object) => (dom.input(element, init), flush()),
  change: (element: Element, init: object) => (dom.change(element, init), flush()),
  keyDown: (element: Element, init: object) => (dom.keyDown(element, init), flush()),
};
// Pierre loads Shiki and the Go grammar before it draws the threads.
const SLOW = { timeout: 15_000 };

const OPEN = { openOnReady: `/reviews/${RUN}` };

// After an action, the page holds the action buttons disabled for HOLD_MS, so a test waits for the
// next button it presses to be enabled.
const enabled = (find: () => HTMLElement) =>
  waitFor(
    () => {
      const button = find();
      expect(button).toBeEnabled();
      return button;
    },
    { timeout: 2_000 },
  );

// An approval goes back to the list, whose line says what it did.
const approved = (name: string) => screen.findByText(`Approved ${name}.`, {}, SLOW);

const thread = (place: string) => screen.findByRole("region", { name: `Draft comment on ${place}` }, SLOW);
// The changes the page asked whooper-draft for; a call with the run ID alone only reads the drafts.
const changes = (host: ReturnType<typeof renderWithFakeHost>) => host.calls("draft").filter((args) => args.length > 1);

describe("Whooper's page with the fake host", () => {
  it("shows the review Prompting Time opened, read with calls of Whooper's actions", async () => {
    const host = renderWithFakeHost(OPEN);
    expect(await screen.findByRole("heading", { name: "refactor(cache): separate the cache configuration" })).toBeInTheDocument();
    // Prompting Time lists the reviews, so the page reads only the status and the review it opened.
    expect(host.received.filter((m) => m.type === "ready")).toHaveLength(1);
    expect(host.calls("show-review")).toEqual([[RUN]]);
    expect(host.calls("status")).toEqual([[]]);
    expect(screen.queryByRole("button", { name: "Back to the queue" })).not.toBeInTheDocument();
    expect(screen.queryByRole("region", { name: "Needs you" })).not.toBeInTheDocument();
    // The first file with a finding shows, with each finding under its line.
    expect(await thread("config_test.go:18")).toBeInTheDocument();
    expect(await thread("config_test.go:43")).toBeInTheDocument();
  }, 30_000);

  it("shows nothing and reads nothing before Prompting Time opens a route", async () => {
    const host = renderWithFakeHost();
    await waitFor(() => expect(host.received.map((m) => m.type)).toEqual(["ready"]));
    await new Promise((resolve) => setTimeout(resolve, 0));
    flush();
    expect(screen.queryByRole("main", { name: "Whooper's reviews" })).not.toBeInTheDocument();
    expect(screen.queryByRole("region", { name: "Needs you" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button")).not.toBeInTheDocument();
  });

  it("changes drafts only through the host and shows the drafts it answers with", async () => {
    const host = renderWithFakeHost(OPEN);
    const nit = await thread("config_test.go:43");
    const bar = screen.getByRole("region", { name: "Submit review" });
    // A safe run starts as an approval with every nit included.
    expect(within(bar).getByText("2 included · 0 left out")).toBeInTheDocument();
    expect(within(bar).getByRole("radio", { name: "Approve" })).toBeChecked();
    expect(within(bar).getByRole("textbox", { name: "Review message" })).toHaveAttribute("placeholder", "Pre-approving to unblock");

    fireEvent.click(within(nit).getByRole("button", { name: "Edit" }));
    fireEvent.input(within(nit).getByRole("textbox", { name: "Comment" }), { target: { value: "**nit:** A `depguard` rule would do." } });
    fireEvent.click(within(nit).getByRole("button", { name: "Save" }));
    await waitFor(() => expect(within(nit).queryByRole("textbox", { name: "Comment" })).not.toBeInTheDocument());
    expect(within(nit).getByText("depguard", { selector: "code" })).toBeInTheDocument();

    fireEvent.click(await enabled(() => within(nit).getByRole("button", { name: "Leave out" })));
    await waitFor(() => expect(within(bar).getByText("1 included · 1 left out")).toBeInTheDocument());
    expect(within(nit).getByText(/left out/)).toBeInTheDocument();

    fireEvent.click(within(bar).getByRole("radio", { name: "Comment" }));
    await waitFor(() => expect(within(bar).getByRole("textbox", { name: "Review message" })).toHaveAttribute("placeholder", "Message (optional)"));
    const message = within(bar).getByRole("textbox", { name: "Review message" });
    fireEvent.input(message, { target: { value: "Thanks, this reads well." } });
    fireEvent.change(message, { target: { value: "Thanks, this reads well." } });

    await waitFor(() =>
      expect(changes(host)).toEqual([
        [RUN, "text", "2", "**nit:** A `depguard` rule would do."],
        [RUN, "leave-out", "2"],
        [RUN, "comment"],
        [RUN, "message", "Thanks, this reads well."],
      ]),
    );
  }, 30_000);

  it("leaves a comment out from its card, folding it to one line, and includes it again, each saying so on the card's line", async () => {
    // Each change waits until the test lets it run, so the card's pending line shows.
    const waiting: Array<() => void> = [];
    const release = async () => {
      await waitFor(() => expect(waiting).toHaveLength(1));
      waiting.shift()!();
    };
    const host = renderWithFakeHost({ ...OPEN, wait: (action, args) => (action === "draft" && args.length > 1 ? new Promise<void>((resolve) => waiting.push(resolve)) : undefined) });
    const nit = await thread("config_test.go:43");
    const bar = screen.getByRole("region", { name: "Submit review" });
    const toggle = within(nit).getByRole("button", { name: "Leave out" });
    fireEvent.click(toggle);
    expect(within(nit).getByRole("status")).toHaveTextContent("Leaving out…");
    expect(nit).toHaveTextContent("Whooper's draft comment · nit · config_test.go:43 · left out");
    expect(nit).toHaveClass("w-thread-folded");
    expect(within(nit).queryByRole("button", { name: "Edit" })).not.toBeInTheDocument();
    await release();
    expect(await within(nit).findByText("Left out.")).toBeInTheDocument();
    await waitFor(() => expect(within(bar).getByText("1 included · 1 left out")).toBeInTheDocument());
    // The same button, so the keyboard's focus stays on it as the card folds.
    expect(within(nit).getByRole("button", { name: "Include" })).toBe(toggle);

    fireEvent.click(toggle);
    expect(within(nit).getByRole("status")).toHaveTextContent("Including…");
    await release();
    expect(await within(nit).findByText("Included.")).toBeInTheDocument();
    await waitFor(() => expect(within(bar).getByText("2 included · 0 left out")).toBeInTheDocument());
    expect(nit).not.toHaveClass("w-thread-folded");
    expect(changes(host)).toEqual([
      [RUN, "leave-out", "2"],
      [RUN, "include", "2"],
    ]);
  }, 30_000);

  it("edits a comment in place, where ⌘↵ saves and Esc cancels", async () => {
    const host = renderWithFakeHost(OPEN);
    const nit = await thread("config_test.go:18");
    fireEvent.click(within(nit).getByRole("button", { name: "Edit" }));
    const editor = within(nit).getByRole("textbox", { name: "Comment" }) as HTMLTextAreaElement;
    const before = editor.value;
    fireEvent.input(editor, { target: { value: "**nit:** not this" } });
    fireEvent.keyDown(editor, { key: "Escape" });
    expect(within(nit).queryByRole("textbox", { name: "Comment" })).not.toBeInTheDocument();
    expect(changes(host)).toEqual([]);

    fireEvent.click(within(nit).getByRole("button", { name: "Edit" }));
    const again = within(nit).getByRole("textbox", { name: "Comment" });
    expect(again).toHaveValue(before);
    fireEvent.input(again, { target: { value: "**nit:** Use `t.Setenv` here." } });
    fireEvent.keyDown(again, { key: "Enter", metaKey: true });
    expect(await within(nit).findByText("Saved.")).toBeInTheDocument();
    await waitFor(() => expect(within(nit).queryByRole("textbox", { name: "Comment" })).not.toBeInTheDocument());
    expect(within(nit).getByText("t.Setenv", { selector: "code" })).toBeInTheDocument();
    expect(changes(host)).toEqual([[RUN, "text", "1", "**nit:** Use `t.Setenv` here."]]);
  }, 30_000);

  it("says Failed: in red on the card when whooper-draft refuses a change, and shows the comment as it was", async () => {
    renderWithFakeHost({ ...OPEN, refuse: (action, args) => (action === "draft" && args[1] === "leave-out" ? "whooper-draft: the drafts are busy" : null) });
    const nit = await thread("config_test.go:43");
    fireEvent.click(within(nit).getByRole("button", { name: "Leave out" }));
    const failed = await within(nit).findByRole("alert");
    expect(failed).toHaveTextContent("Failed: whooper-draft: the drafts are busy");
    expect(within(failed).getByText("Failed:")).toHaveClass("w-failed");
    await waitFor(() => expect(nit).toHaveTextContent("· included"));
    expect(within(screen.getByRole("region", { name: "Submit review" })).getByText("2 included · 0 left out")).toBeInTheDocument();
  }, 30_000);

  it("discards the user's own comment with whooper draft remove: the card goes, the Submit count drops, and the bar says so", async () => {
    const host = renderWithFakeHost(OPEN);
    await thread("config_test.go:18");
    host.changeFromElsewhere(RUN, "add", "internal/cacheconfig/config_test.go", "RIGHT", "12", "Why a second bound?");
    const mine = await thread("config_test.go:12");
    const bar = screen.getByRole("region", { name: "Submit review" });
    await waitFor(() => expect(within(bar).getByText("3 included · 0 left out")).toBeInTheDocument());
    expect(mine).toHaveTextContent("You · draft comment · config_test.go:12 · included");
    expect(within(mine).queryByRole("button", { name: "Ask about this" })).not.toBeInTheDocument();
    // Whooper's findings have Leave out, not Discard.
    expect(within(await thread("config_test.go:18")).queryByRole("button", { name: "Discard" })).not.toBeInTheDocument();

    fireEvent.click(within(mine).getByRole("button", { name: "Discard" }));
    // The click shows at once, before the host answers.
    expect(within(mine).getByRole("status")).toHaveTextContent("Discarding…");
    expect(await within(bar).findByRole("status")).toHaveTextContent("Discarded. Your draft comment on config_test.go:12 is out of the review.");
    expect(within(bar).getByText("2 included · 0 left out")).toBeInTheDocument();
    expect(screen.queryByRole("region", { name: "Draft comment on config_test.go:12" })).not.toBeInTheDocument();
    expect(changes(host)).toEqual([[RUN, "remove", "you-1"]]);
  }, 30_000);

  it("keeps the card and says Failed: in red when whooper draft remove refuses", async () => {
    const host = renderWithFakeHost({
      ...OPEN,
      refuse: (action, args) => (action === "draft" && args[1] === "remove" ? "whooper-draft: the drafts are busy" : null),
    });
    await thread("config_test.go:18");
    host.changeFromElsewhere(RUN, "add", "internal/cacheconfig/config_test.go", "RIGHT", "12", "Why a second bound?");
    const mine = await thread("config_test.go:12");
    fireEvent.click(within(mine).getByRole("button", { name: "Discard" }));
    expect(await within(mine).findByRole("alert")).toHaveTextContent("Failed: whooper-draft: the drafts are busy");
    expect(within(screen.getByRole("region", { name: "Submit review" })).getByText("3 included · 0 left out")).toBeInTheDocument();
    expect(mine).toHaveTextContent("You · draft comment · config_test.go:12 · included");
  }, 30_000);

  it("shows an Ask answer's comment as From Ask, and the confirmation marks it as a vetted AI comment, edited or not, but not the user's own", async () => {
    const confirmSubmit = vi.fn().mockResolvedValue(true);
    const host = renderWithFakeHost({ ...OPEN, confirmSubmit });
    await thread("config_test.go:18");
    host.changeFromElsewhere(RUN, "add", "internal/cacheconfig/config_test.go", "RIGHT", "12", "Why a second bound?");
    host.changeFromElsewhere(RUN, "add", "internal/cacheconfig/config_test.go", "RIGHT", "13", "It caps retries.", "--from-ask", "1");
    const answer = await thread("config_test.go:13");
    expect(answer).toHaveTextContent("From Ask · draft comment · config_test.go:13 · included");
    expect(await thread("config_test.go:12")).toHaveTextContent("You · draft comment · config_test.go:12 · included");
    fireEvent.click(within(answer).getByRole("button", { name: "Edit" }));
    fireEvent.input(within(answer).getByRole("textbox", { name: "Comment" }), { target: { value: "It caps retries at 3." } });
    fireEvent.click(within(answer).getByRole("button", { name: "Save" }));
    await waitFor(() => expect(within(answer).queryByRole("textbox", { name: "Comment" })).not.toBeInTheDocument());

    const bar = screen.getByRole("region", { name: "Submit review" });
    fireEvent.click(await enabled(() => within(bar).getByRole("button", { name: "Submit review" })));
    expect(await approved("example-org/widgets#101")).toBeInTheDocument();
    const shown = confirmSubmit.mock.calls[0][0] as string;
    const bodies = JSON.parse(shown.slice(shown.indexOf("{"))).comments.map((c: { body: string }) => c.body);
    expect(bodies.slice(-2)).toEqual(["Why a second bound?", "AI comment (vetted)\n\nIt caps retries at 3."]);
  }, 30_000);

  it("shows whooper-draft's refusal in the thread and keeps the editor open", async () => {
    renderWithFakeHost(OPEN);
    const nit = await thread("config_test.go:18");
    fireEvent.click(within(nit).getByRole("button", { name: "Edit" }));
    fireEvent.input(within(nit).getByRole("textbox", { name: "Comment" }), { target: { value: "  " } });
    fireEvent.click(within(nit).getByRole("button", { name: "Save" }));
    expect(await within(nit).findByRole("alert")).toHaveTextContent(
      "whooper-draft: the text is empty; to drop the comment, leave the finding out",
    );
    expect(within(nit).getByRole("textbox", { name: "Comment" })).toHaveValue("  ");
  }, 30_000);

  it("asks the host to submit, which confirms first, and locks the review once it posted", async () => {
    const confirmSubmit = vi.fn().mockResolvedValueOnce(false).mockResolvedValueOnce(true);
    const host = renderWithFakeHost({ ...OPEN, confirmSubmit });
    await thread("config_test.go:18");
    const bar = screen.getByRole("region", { name: "Submit review" });
    fireEvent.click(within(bar).getByRole("button", { name: "Submit review" }));
    expect(await within(bar).findByRole("alert")).toHaveTextContent("Nothing ran: the confirmation was cancelled.");

    fireEvent.click(await enabled(() => within(bar).getByRole("button", { name: "Submit review" })));
    expect(await approved("example-org/widgets#101")).toBeInTheDocument();
    // The page passes the run ID alone; Prompting Time adds --print and --expect for its confirmation.
    expect(host.calls("submit")).toEqual([[RUN], [RUN]]);
    // The confirmation showed whooper-submit's request: both nits, as one approval.
    const shown = confirmSubmit.mock.calls[1][0] as string;
    const request = JSON.parse(shown.slice(shown.indexOf("{")));
    expect(request.event).toBe("APPROVE");
    expect(request.body).toBe("Pre-approving to unblock");
    expect(request.comments.map((c: { line: number }) => c.line)).toEqual([18, 43]);
    expect(request.comments[0].body).toMatch(/^AI comment \(vetted\)\n\n\*\*nit:\*\* /);
    // Opened again, the review takes no more changes.
    host.open(`/reviews/${RUN}`);
    const again = await screen.findByRole("region", { name: "Submit review" }, SLOW);
    await waitFor(() => expect(within(again).getByRole("button", { name: "Submit review" })).toBeDisabled());
    const locked = await thread("config_test.go:18");
    expect(within(locked).getByRole("button", { name: "Leave out" })).toBeDisabled();
    expect(within(locked).getByRole("button", { name: "Edit" })).toBeDisabled();
    expect(within(locked).getByRole("button", { name: "Leave out" })).toHaveAccessibleDescription("The review was submitted, so its drafts no longer change.");
  }, 30_000);

  it("sends the @-mentions whooper-submit refused once the user presses Send with the mentions", async () => {
    const confirmSubmit = vi.fn().mockResolvedValue(true);
    const host = renderWithFakeHost({ ...OPEN, confirmSubmit });
    const nit = await thread("config_test.go:18");
    fireEvent.click(within(nit).getByRole("button", { name: "Edit" }));
    fireEvent.input(within(nit).getByRole("textbox", { name: "Comment" }), { target: { value: "**nit:** @sam owns this test." } });
    fireEvent.click(within(nit).getByRole("button", { name: "Save" }));
    await waitFor(() => expect(within(nit).queryByRole("textbox", { name: "Comment" })).not.toBeInTheDocument());
    const bar = screen.getByRole("region", { name: "Submit review" });
    // Nothing shows until a submit comes back refused.
    expect(within(bar).queryByRole("button", { name: "Send with the mentions" })).not.toBeInTheDocument();

    fireEvent.click(within(bar).getByRole("button", { name: "Submit review" }));
    // whooper-submit's stderr is the reason, and the refusal is not repeated as an error.
    expect(await within(bar).findByText(/the review @-mentions someone, and posting would notify them/)).toBeInTheDocument();
    expect(within(bar).queryByRole("alert")).not.toBeInTheDocument();
    expect(within(bar).queryByRole("button", { name: "Approve anyway" })).not.toBeInTheDocument();
    fireEvent.click(await enabled(() => within(bar).getByRole("button", { name: "Send with the mentions" })));
    expect(await approved("example-org/widgets#101")).toBeInTheDocument();
    expect(host.refusals).toEqual([12]);
    expect(host.calls("submit")).toEqual([[RUN], [RUN, "--allow-mentions"]]);
    expect(confirmSubmit).toHaveBeenCalledTimes(1);
    expect(within(bar).queryByRole("button", { name: "Send with the mentions" })).not.toBeInTheDocument();
  }, 30_000);

  it("approves anyway, then sends the mentions, each after its own refusal", async () => {
    const newest = "20310727T011502Z-107";
    const host = renderWithFakeHost({ openOnReady: `/reviews/${newest}`, confirmSubmit: () => true });
    const bar = await screen.findByRole("region", { name: "Submit review" }, SLOW);
    // The run has a question, so it is not safe to approve, and its drafts start as a comment.
    fireEvent.click(within(bar).getByRole("radio", { name: "Approve" }));
    await waitFor(() => expect(within(bar).getByRole("radio", { name: "Approve" })).toBeChecked());
    const message = within(bar).getByRole("textbox", { name: "Review message" });
    fireEvent.input(message, { target: { value: "Thanks @jordan" } });
    fireEvent.change(message, { target: { value: "Thanks @jordan" } });
    await waitFor(() => expect(changes(host)).toContainEqual([newest, "message", "Thanks @jordan"]));

    fireEvent.click(within(bar).getByRole("button", { name: "Submit review" }));
    expect(await within(bar).findByText(/the run is not safe to approve/)).toBeInTheDocument();
    fireEvent.click(await enabled(() => within(bar).getByRole("button", { name: "Approve anyway" })));
    fireEvent.click(await enabled(() => within(bar).getByRole("button", { name: "Send with the mentions" })));
    expect(await approved("example-org/widgets#107")).toBeInTheDocument();
    expect(host.refusals).toEqual([11, 12]);
    expect(host.calls("submit")).toEqual([[newest], [newest, "--approve-anyway"], [newest, "--approve-anyway", "--allow-mentions"]]);
  }, 30_000);

  it("names the included comments outside the PR's change when whooper-submit refuses them, and submits once they're left out", async () => {
    const confirmSubmit = vi.fn().mockResolvedValue(true);
    // Finding 2 moved to line 30 of config_test.go, which the PR leaves alone, so the review run marked it outside the diff.
    const findings = reviewRecords().find((record) => record.run_id === RUN)!.findings!;
    const moved = { ...findings, findings: findings.findings.map((f) => (f.id === "2" ? { ...f, line: 30, in_diff: false } : f)) };
    const host = renderWithFakeHost({ ...OPEN, confirmSubmit, shown: { [RUN]: { findings: moved } } });
    const outside = await thread("config_test.go:30");
    const bar = screen.getByRole("region", { name: "Submit review" });
    // The approval the safe run starts as leaves it out, since GitHub would refuse it, and its card says why.
    expect(outside).toHaveTextContent("Whooper's draft comment · nit · config_test.go:30 · left out: line isn't in the PR's diff");
    expect(within(bar).getByText("1 included · 1 left out")).toBeInTheDocument();
    // The user includes it anyway.
    fireEvent.click(within(outside).getByRole("button", { name: "Include" }));
    await waitFor(() => expect(within(bar).getByText("2 included · 0 left out")).toBeInTheDocument());
    fireEvent.click(await enabled(() => within(bar).getByRole("button", { name: "Submit review" })));
    const why = "Some included comments sit on lines outside this PR's change. Leave them out or make the point in the review's message.";
    expect(await within(bar).findByText(why)).toBeInTheDocument();
    expect(within(bar).getByText("finding 2: The import test could be a depguard rule (internal/cacheconfig/config_test.go:30)")).toBeInTheDocument();
    // It is not repeated as an error, and no flag lets it through.
    expect(within(bar).queryByRole("alert")).not.toBeInTheDocument();
    expect(within(bar).queryByRole("button", { name: "Approve anyway" })).not.toBeInTheDocument();
    expect(within(bar).queryByRole("button", { name: "Send with the mentions" })).not.toBeInTheDocument();
    expect(host.refusals).toEqual([14]);
    expect(confirmSubmit).not.toHaveBeenCalled();

    // Leaving the comment out lets the review post.
    fireEvent.click(await enabled(() => within(outside).getByRole("button", { name: "Leave out" })));
    await waitFor(() => expect(within(bar).getByText("1 included · 1 left out")).toBeInTheDocument());
    fireEvent.click(await enabled(() => within(bar).getByRole("button", { name: "Submit review" })));
    expect(await approved("example-org/widgets#101")).toBeInTheDocument();
    expect(screen.queryByText(why)).not.toBeInTheDocument();
    const shown = confirmSubmit.mock.calls[0][0] as string;
    expect(JSON.parse(shown.slice(shown.indexOf("{"))).comments.map((c: { line: number }) => c.line)).toEqual([18]);
  }, 30_000);

  it("submits a comment review without comments once its message is saved", async () => {
    const newest = "20310727T011502Z-107";
    const confirmSubmit = vi.fn().mockResolvedValue(true);
    const host = renderWithFakeHost({ openOnReady: `/reviews/${newest}`, confirmSubmit });
    const bar = await screen.findByRole("region", { name: "Submit review" }, SLOW);
    // The run has a question, so it is not safe to approve, and its drafts start as a comment with
    // both its comments included.
    expect(within(bar).getByText("2 included · 0 left out")).toBeInTheDocument();
    expect(within(bar).getByRole("radio", { name: "Comment" })).toBeChecked();
    // With both left out there is nothing to submit, and a message of blanks changes nothing.
    host.changeFromElsewhere(newest, "leave-out", "1");
    host.changeFromElsewhere(newest, "leave-out", "2");
    await waitFor(() => expect(within(bar).getByText("0 included · 2 left out")).toBeInTheDocument());
    expect(within(bar).getByRole("button", { name: "Submit review" })).toBeDisabled();
    const message = within(bar).getByRole("textbox", { name: "Review message" });
    fireEvent.input(message, { target: { value: "  " } });
    fireEvent.change(message, { target: { value: "  " } });
    await waitFor(() => expect(changes(host)).toEqual([[newest, "message", "  "]]));
    expect(within(bar).getByRole("button", { name: "Submit review" })).toBeDisabled();

    fireEvent.input(message, { target: { value: "Thanks, nothing from me." } });
    fireEvent.change(message, { target: { value: "Thanks, nothing from me." } });
    fireEvent.click(await enabled(() => within(bar).getByRole("button", { name: "Submit review" })));
    expect(await within(bar).findByText(/posted the review/)).toBeInTheDocument();
    // The confirmation showed whooper-submit's request: the message alone, as a comment review.
    const shown = confirmSubmit.mock.calls[0][0] as string;
    const request = JSON.parse(shown.slice(shown.indexOf("{")));
    expect([request.event, request.body, request.comments]).toEqual(["COMMENT", "Thanks, nothing from me.", []]);
  }, 30_000);

  it("keeps a half-typed draft when the diff rebuilds", async () => {
    const host = renderWithFakeHost(OPEN);
    const first = await thread("config_test.go:18");
    fireEvent.click(within(first).getByRole("button", { name: "Edit" }));
    const editor = within(first).getByRole("textbox", { name: "Comment" }) as HTMLTextAreaElement;
    fireEvent.input(editor, { target: { value: "**nit:** half-typed" } });
    const slot = first.closest("[data-annotation-slot]");

    // A file of the run changed, so the page reads the review again: the patch is parsed again, and
    // Pierre builds every thread's element anew.
    host.changed([`runs/${RUN}/findings.json`]);
    await waitFor(() => expect(slot).not.toBeInTheDocument(), SLOW);
    // A change from a terminal, which the page reads as the drafts alone, and a switch to one column.
    host.changeFromElsewhere(RUN, "leave-out", "2");
    fireEvent.click(screen.getByRole("button", { name: "Unified" }));
    await waitFor(() => expect(within(screen.getByRole("region", { name: "Submit review" })).getByText("1 included · 1 left out")).toBeInTheDocument());

    const again = await thread("config_test.go:18");
    expect(again).toBe(first);
    expect(within(again).getByRole("textbox", { name: "Comment" })).toBe(editor);
    expect(editor.value).toBe("**nit:** half-typed");
    expect(again.closest("[data-annotation-slot]")).not.toBe(slot);
  }, 30_000);

  it("asks the host about a finding and shows the answer under it", async () => {
    const host = renderWithFakeHost(OPEN);
    const nit = await thread("config_test.go:18");
    fireEvent.click(within(nit).getByRole("button", { name: "Ask about this" }));
    fireEvent.input(within(nit).getByRole("textbox", { name: "Question about this finding" }), {
      target: { value: "Does TestValidate cover the same bound?" },
    });
    fireEvent.click(within(nit).getByRole("button", { name: "Ask" }));
    expect(await within(nit).findByText(/stands in for whooper-ask/)).toBeInTheDocument();
    expect(within(nit).getByText("Does TestValidate cover the same bound?")).toBeInTheDocument();
    expect(host.calls("ask")).toEqual([[RUN, "Does TestValidate cover the same bound?", "--finding", "1"]]);
  }, 30_000);

  it("enables a card's Ask as soon as its question isn't blank, while another Ask runs, and asks on ⌘↵", async () => {
    let release = () => {};
    const host = renderWithFakeHost({
      ...OPEN,
      wait: (action, args) => (action === "ask" && args[1] === "First?" ? new Promise<void>((resolve) => (release = resolve)) : undefined),
    });
    const first = await thread("config_test.go:18");
    fireEvent.click(within(first).getByRole("button", { name: "Ask about this" }));
    fireEvent.input(within(first).getByRole("textbox", { name: "Question about this finding" }), { target: { value: "First?" } });
    fireEvent.click(within(first).getByRole("button", { name: "Ask" }));
    expect(within(first).getByRole("button", { name: "Asking…" })).toBeDisabled();

    // The first Ask still waits for Whooper's agent; the second card's Ask does not wait for it.
    const second = await thread("config_test.go:43");
    fireEvent.click(within(second).getByRole("button", { name: "Ask about this" }));
    const box = within(second).getByRole("textbox", { name: "Question about this finding" });
    expect(within(second).getByRole("button", { name: "Ask" })).toBeDisabled();
    fireEvent.input(box, { target: { value: "   " } });
    expect(within(second).getByRole("button", { name: "Ask" })).toBeDisabled();
    fireEvent.input(box, { target: { value: "Is this true?" } });
    expect(within(second).getByRole("button", { name: "Ask" })).toBeEnabled();
    fireEvent.keyDown(box, { key: "Enter", metaKey: true });
    expect(await within(second).findByText("Is this true?")).toHaveClass("w-answer-question");
    expect(within(second).queryByRole("textbox", { name: "Question about this finding" })).not.toBeInTheDocument();

    release();
    expect(await within(first).findByText("First?")).toHaveClass("w-answer-question");
    expect(host.calls("ask")).toEqual([
      [RUN, "First?", "--finding", "1"],
      [RUN, "Is this true?", "--finding", "2"],
    ]);
  }, 30_000);

  it("skips and removes the review from its header, and undoes either", async () => {
    const host = renderWithFakeHost(OPEN);
    await thread("config_test.go:18");
    fireEvent.click(await screen.findByRole("button", { name: "Skip" }));
    expect(await screen.findByText("Skipped")).toBeInTheDocument();
    fireEvent.click(await enabled(() => screen.getByRole("button", { name: "Undo" })));
    expect(await screen.findByRole("button", { name: "Skip" })).toBeInTheDocument();
    expect(host.calls("skip")).toEqual([[RUN], [RUN, "--undo"]]);

    fireEvent.click(await enabled(() => screen.getByRole("button", { name: "Remove" })));
    const banner = await screen.findByRole("note");
    expect(banner).toHaveTextContent("Removed from your lists");
    // A removed review can't be skipped or removed again, only restored.
    expect(screen.queryByRole("button", { name: "Skip" })).not.toBeInTheDocument();
    fireEvent.click(await enabled(() => within(banner).getByRole("button", { name: "Restore" })));
    await waitFor(() => expect(screen.queryByRole("note")).not.toBeInTheDocument());
    expect(host.calls("remove")).toEqual([[RUN], [RUN, "--undo"]]);
  }, 30_000);

  it("holds the action buttons after an action, also on the review Prompting Time opens next", async () => {
    const host = renderWithFakeHost(OPEN);
    await thread("config_test.go:18");
    fireEvent.click(await screen.findByRole("button", { name: "Skip" }));
    expect(await screen.findByText("Skipped")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Undo" })).toBeDisabled();
    expect(within(screen.getByRole("region", { name: "Submit review" })).getByRole("button", { name: "Submit review" })).toBeDisabled();
    // Prompting Time opens the next review under Needs you, since the skip moved this one to Done, and
    // a second click meant for Skip must not rerun it.
    host.open("/reviews/20310727T005510Z-109");
    const rerun = await screen.findByRole("button", { name: "Rerun review" });
    expect(rerun).toBeDisabled();
    fireEvent.click(rerun);
    await enabled(() => screen.getByRole("button", { name: "Rerun review" }));
    expect(host.calls("retry")).toEqual([]);
  });

  it("skips a review that still runs, which stops it", async () => {
    const running = "20310727T014000Z-120";
    const host = renderWithFakeHost({ openOnReady: `/reviews/${running}` });
    expect(await screen.findByRole("heading", { name: "Reviewing…" })).toBeInTheDocument();
    fireEvent.click(await screen.findByRole("button", { name: "Skip" }));
    expect(await screen.findByText("Skipped")).toBeInTheDocument();
    expect(host.calls("skip")).toEqual([[running]]);
    // Remove still waits for the review to end.
    expect(screen.queryByRole("button", { name: "Remove" })).not.toBeInTheDocument();
  });

  it("opens the pull request on GitHub through the host when its owner/repo#number in the header is clicked", async () => {
    const host = renderWithFakeHost(OPEN);
    const link = await screen.findByRole("link", { name: "example-org/widgets#101" });
    expect(link).toHaveAttribute("href", "https://github.com/example-org/widgets/pull/101");
    // A link with an href takes keyboard focus, and Enter on it clicks it.
    link.focus();
    expect(link).toHaveFocus();
    expect(dom.click(link)).toBe(false);
    flush();
    await waitFor(() => expect(host.opened).toEqual(["https://github.com/example-org/widgets/pull/101"]));
    expect(host.received.filter((m) => m.type === "open_url")).toEqual([
      { version: 2, type: "open_url", id: expect.any(Number), url: "https://github.com/example-org/widgets/pull/101" },
    ]);
    await waitFor(() => expect(screen.queryByText("Opening the pull request on GitHub…")).not.toBeInTheDocument());
    expect(screen.queryByText("Failed:")).not.toBeInTheDocument();
  });

  it("links a review without a url to GitHub's address for its PR, and says why when the host refuses to open one", async () => {
    const reviews = status().reviews.map((review) =>
      review.run_id === RUN ? { ...review, url: null } : review.run_id === "20310727T005510Z-109" ? { ...review, url: "https://gist.github.com/x" } : review,
    );
    const host = renderWithFakeHost({ ...OPEN, status: { reviews } });
    const link = await screen.findByRole("link", { name: "example-org/widgets#101" });
    expect(link).toHaveAttribute("href", "https://github.com/example-org/widgets/pull/101");

    host.open("/reviews/20310727T005510Z-109");
    fireEvent.click(await screen.findByRole("link", { name: "sample-org/gadgets#109" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Failed: Whooper's manifest does not list https://gist.github.com in page.open_urls, so Prompting Time did not open it.",
    );
    expect(host.opened).toEqual([]);
  });

  it("shows a failed review: why it failed, earlier answers, Ask why, and Rerun review", async () => {
    const failed = "20310727T005510Z-109";
    const host = renderWithFakeHost({ openOnReady: `/reviews/${failed}` });
    expect(await screen.findByRole("heading", { name: "Review failed" })).toBeInTheDocument();
    expect(screen.getByText("The review agent left no usable findings")).toBeInTheDocument();
    expect(screen.getByLabelText("Why it failed")).toHaveTextContent("the review run exited 0 without findings");
    expect(screen.getByText("Why did this review fail?")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Ask why" }));
    fireEvent.input(screen.getByRole("textbox", { name: "Question" }), { target: { value: "Did it run out of time?" } });
    fireEvent.click(screen.getByRole("button", { name: "Ask" }));
    expect(await screen.findByText(/about: Did it run out of time\?/)).toBeInTheDocument();
    expect(host.calls("ask")).toEqual([[failed, "Did it run out of time?"]]);

    fireEvent.click(await enabled(() => screen.getByRole("button", { name: "Rerun review" })));
    // The line says at once that the rerun is being queued, then what whooper-rerun printed.
    expect(screen.getByRole("status")).toHaveTextContent("Queuing a rerun…");
    const queued = await waitFor(() => {
      const line = screen.getByRole("status");
      expect(line).toHaveTextContent("queued another review of sample-org/gadgets#109");
      return line;
    });
    fireEvent.click(await enabled(() => within(queued).getByRole("button", { name: "Poll now" })));
    await waitFor(() => expect(host.calls("round")).toEqual([[]]));
    await waitFor(() => expect(screen.getByRole("status")).toHaveTextContent("Polled GitHub and Slack."));
    expect(host.calls("retry")).toEqual([[failed]]);
  });

  it("shows a failed setup script's last lines and where its whole log is", async () => {
    const failed = "20310727T005510Z-109";
    const log = "/state/runs/20310727T005510Z-109/setup.log";
    renderWithFakeHost({
      openOnReady: `/reviews/${failed}`,
      shown: {
        [failed]: {
          failure: `/config/setup.sh failed: exit status 1\n\nThe last lines of ${log}, which holds all it printed:\n{"msg":"Evaluations service failed","error":"invalid ClickHouse TLS mode \\"\\""}\nexit status 1\n`,
          failure_log: log,
          cause: { id: "setup_failed", summary: "The repo's setup script failed", scope: "all" },
        },
      },
    });
    expect(await screen.findByRole("heading", { name: "Review failed" })).toBeInTheDocument();
    expect(screen.getByLabelText("Why it failed")).toHaveTextContent('invalid ClickHouse TLS mode \\"\\"');
    expect(screen.getByText(log)).toBeInTheDocument();
  });

  it("links a review that waits to the cause that stops every review, and the cause back to it", async () => {
    const waits = "20310727T013000Z-115";
    renderWithFakeHost({ openOnReady: `/reviews/${waits}` });
    expect(await screen.findByRole("heading", { name: "Waiting · Docker isn't running" })).toBeInTheDocument();
    fireEvent.click(await screen.findByRole("button", { name: "See all 1 review waiting" }));
    expect(await screen.findByRole("heading", { name: "Docker isn't running" })).toBeInTheDocument();
    const held = screen.getByRole("list", { name: "Reviews it holds back" });
    fireEvent.click(within(held).getByRole("button", { name: /example-org\/widgets#115/ }));
    expect(await screen.findByRole("heading", { name: "Waiting · Docker isn't running" })).toBeInTheDocument();
  });

  it("opens each route Prompting Time sends, such as a blocker's", async () => {
    const host = renderWithFakeHost(OPEN);
    await thread("config_test.go:18");
    host.open("/causes/docker_unavailable");
    expect(await screen.findByRole("heading", { name: "Docker isn't running" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Poll now" }));
    await waitFor(() => expect(host.calls("round")).toEqual([[]]));
  });

  it("shows an earlier version read-only, and new commits since the newest", async () => {
    renderWithFakeHost({ openOnReady: "/reviews/20310726T120000Z-107" });
    const note = await screen.findByText(/Review 1 of 2, read-only/);
    expect(screen.queryByRole("button", { name: "Skip" })).not.toBeInTheDocument();
    expect(await within(screen.getByRole("region", { name: "Submit review" })).findByRole("button", { name: "Submit review" })).toBeDisabled();
    fireEvent.click(within(note.closest("[role=note]") as HTMLElement).getByRole("button", { name: "Open review 2" }));
    const commits = (await screen.findByText("New commits since this review")).closest("[role=note]");
    expect(commits).toHaveTextContent("it reviewed f1abd4c; the pull request is at c83d20e.");
    expect(screen.getByRole("button", { name: "Rerun review" })).toBeInTheDocument();
    expect(screen.getByRole("combobox", { name: "Versions of this review" })).toHaveValue("20310727T011502Z-107");
  }, 30_000);

  it("reads the review again only when one of its run's files changed", async () => {
    const host = renderWithFakeHost(OPEN);
    await thread("config_test.go:18");
    host.changed(["poll/github.json"]);
    await waitFor(() => expect(host.calls("status")).toHaveLength(2));
    // Nothing of the run changed, so the page reads neither the review nor its drafts.
    expect([host.calls("show-review").length, host.calls("draft").length]).toEqual([1, 0]);
    host.changed(null);
    await waitFor(() => expect(host.calls("show-review")).toHaveLength(2));
  });

  describe("the diff of a review's patch", () => {
    const ORDERS = "services/shop/internal/orders/";
    const findings: FindingsResult = {
      status: "reviewed",
      skip_reason: "",
      approval: { verdict: "approve_once_ci_passes", reason: "Both guards have tests." },
      findings: [{ id: "f1", path: `${ORDERS}field.go`, line: 23, side: "RIGHT", in_diff: true, title: "Say which field", draft: "**nit:** Name the parameter.", kind: "nit" }],
    };
    const drawnLines = () => document.querySelector("diffs-container")?.shadowRoot?.querySelectorAll("[data-line]").length ?? 0;

    it("draws every file of a patch of changed Go files, with the finding under its line", async () => {
      renderWithFakeHost({ ...OPEN, shown: { [RUN]: { diff: ORDERS_PATCH, findings } } });
      expect(await thread("field.go:23")).toBeInTheDocument();
      const list = screen.getByRole("navigation", { name: "Changed files" });
      expect(list).toHaveTextContent("4 files");
      expect(within(list).getAllByRole("button").map((b) => b.title)).toEqual(["sort.go", "sort_test.go", "field.go", "field_test.go"].map((name) => ORDERS + name));
      expect(screen.getByRole("article", { name: `${ORDERS}field.go` })).toBeInTheDocument();
      await waitFor(() => expect(drawnLines()).toBeGreaterThan(0), SLOW);
      expect(screen.queryByRole("alert", { name: "Couldn't show the diff" })).not.toBeInTheDocument();
    }, 30_000);

    it("says why it can't show a patch it reads no file from, and shows the patch, in place of a blank diff", async () => {
      const patch = "this is not\na patch\n";
      renderWithFakeHost({ ...OPEN, shown: { [RUN]: { diff: patch } } });
      const problem = await screen.findByRole("alert", { name: "Couldn't show the diff" }, SLOW);
      expect(problem).toHaveTextContent("Couldn't show the diff: no file's changes could be read from the patch.");
      expect(within(problem).getByLabelText("The raw patch").textContent).toBe(patch);
      expect(screen.getByRole("navigation", { name: "Changed files" })).toHaveTextContent("0 files");
    }, 30_000);

    it("names a file whose lines it can't read, shows the patch, and still draws the files it can", async () => {
      const patch = ORDERS_PATCH.replace("@@ -20,6 +20,9 @@ const (", "@@ -x,6 +20,9 @@ const (");
      renderWithFakeHost({ ...OPEN, shown: { [RUN]: { diff: patch, findings: { ...findings, findings: [] } } } });
      const problem = await screen.findByRole("alert", { name: "Couldn't show the diff" }, SLOW);
      expect(problem).toHaveTextContent(`Couldn't show the diff: the changed lines of ${ORDERS}field.go could not be read.`);
      expect(within(problem).getByLabelText("The raw patch").textContent).toBe(patch);
      expect(screen.getByRole("article", { name: `${ORDERS}sort.go` })).toBeInTheDocument();
      await waitFor(() => expect(drawnLines()).toBeGreaterThan(0), SLOW);
    }, 30_000);
  });
});
