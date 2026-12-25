import { fireEvent as dom, screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { describe, expect, it, vi } from "vitest";
import { reviewRecords, ORDERS_PATCH, status } from "./fixtures";
import type { AskChat, FindingsResult, Shown } from "./protocol";
import { renderWithFakeHost } from "./test/connect";
import { usePageCss } from "./test/layout";
import { getStatus, findStatus } from "./test/status";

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
// The changes the page asked wooper-draft for; a call with the run ID alone only reads the drafts.
const changes = (host: ReturnType<typeof renderWithFakeHost>) => host.calls("draft").filter((args) => args.length > 1);

describe("Wooper's page with the fake host", () => {
  it("shows the review Prompting Time opened, read with calls of Wooper's actions", async () => {
    const host = renderWithFakeHost(OPEN);
    expect(await screen.findByRole("heading", { name: "refactor(cache): separate the cache configuration" })).toBeInTheDocument();
    // Prompting Time lists the reviews, so the page reads only the status and the review it opened.
    expect(host.received.filter((m) => m.type === "ready")).toHaveLength(1);
    expect(host.reviewCalls()).toEqual([[RUN]]);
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
    expect(screen.queryByRole("main", { name: "Wooper's reviews" })).not.toBeInTheDocument();
    expect(screen.queryByRole("region", { name: "Needs you" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button")).not.toBeInTheDocument();
  });

  it("shows light or dark as Prompting Time says once the page is ready, and switches when it switches", async () => {
    const root = document.documentElement;
    try {
      const host = renderWithFakeHost({ ...OPEN, theme: "dark" });
      await waitFor(() => expect(root).toHaveAttribute("data-theme", "dark"));
      host.theme("light");
      await waitFor(() => expect(root).toHaveAttribute("data-theme", "light"));
    } finally {
      root.removeAttribute("data-theme");
    }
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
    expect(getStatus(nit)).toHaveTextContent("Leaving out…");
    expect(nit).toHaveTextContent("Wooper's draft comment · nit · config_test.go:43 · left out");
    expect(nit).toHaveClass("w-thread-folded");
    // What app.css shades a left-out card by, apart from the included ones.
    expect(nit).toHaveAttribute("data-included", "no");
    expect(within(nit).queryByRole("button", { name: "Edit" })).not.toBeInTheDocument();
    await release();
    expect(await within(nit).findByText("Left out.")).toBeInTheDocument();
    await waitFor(() => expect(within(bar).getByText("1 included · 1 left out")).toBeInTheDocument());
    // The same button, so the keyboard's focus stays on it as the card folds.
    expect(within(nit).getByRole("button", { name: "Include" })).toBe(toggle);

    fireEvent.click(toggle);
    expect(getStatus(nit)).toHaveTextContent("Including…");
    await release();
    expect(await within(nit).findByText("Included.")).toBeInTheDocument();
    await waitFor(() => expect(within(bar).getByText("2 included · 0 left out")).toBeInTheDocument());
    expect(nit).not.toHaveClass("w-thread-folded");
    expect(nit).toHaveAttribute("data-included", "yes");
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

  it("says Failed: in red on the card when wooper-draft refuses a change, and shows the comment as it was", async () => {
    renderWithFakeHost({ ...OPEN, refuse: (action, args) => (action === "draft" && args[1] === "leave-out" ? "wooper-draft: the drafts are busy" : null) });
    const nit = await thread("config_test.go:43");
    fireEvent.click(within(nit).getByRole("button", { name: "Leave out" }));
    const failed = await within(nit).findByRole("alert");
    expect(failed).toHaveTextContent("Failed: wooper-draft: the drafts are busy");
    expect(within(failed).getByText("Failed:").closest("[data-failed]")).not.toBeNull();
    await waitFor(() => expect(nit).toHaveTextContent("· included"));
    expect(within(screen.getByRole("region", { name: "Submit review" })).getByText("2 included · 0 left out")).toBeInTheDocument();
  }, 30_000);

  it("discards the user's own comment with wooper draft remove: the card goes, the Submit count drops, and the bar says so", async () => {
    const host = renderWithFakeHost(OPEN);
    await thread("config_test.go:18");
    host.changeFromElsewhere(RUN, "add", "internal/cacheconfig/config_test.go", "RIGHT", "12", "Why a second bound?");
    const mine = await thread("config_test.go:12");
    const bar = screen.getByRole("region", { name: "Submit review" });
    await waitFor(() => expect(within(bar).getByText("3 included · 0 left out")).toBeInTheDocument());
    expect(mine).toHaveTextContent("You · draft comment · config_test.go:12 · included");
    // Wooper's findings have Leave out, not Discard.
    expect(within(await thread("config_test.go:18")).queryByRole("button", { name: "Discard" })).not.toBeInTheDocument();

    fireEvent.click(within(mine).getByRole("button", { name: "Discard" }));
    // The click shows at once, before the host answers.
    expect(getStatus(mine)).toHaveTextContent("Discarding…");
    expect(await findStatus(bar)).toHaveTextContent("Discarded. Your draft comment on config_test.go:12 is out of the review.");
    expect(within(bar).getByText("2 included · 0 left out")).toBeInTheDocument();
    expect(screen.queryByRole("region", { name: "Draft comment on config_test.go:12" })).not.toBeInTheDocument();
    expect(changes(host)).toEqual([[RUN, "remove", "you-1"]]);
  }, 30_000);

  it("keeps the card and says Failed: in red when wooper draft remove refuses", async () => {
    const host = renderWithFakeHost({
      ...OPEN,
      refuse: (action, args) => (action === "draft" && args[1] === "remove" ? "wooper-draft: the drafts are busy" : null),
    });
    await thread("config_test.go:18");
    host.changeFromElsewhere(RUN, "add", "internal/cacheconfig/config_test.go", "RIGHT", "12", "Why a second bound?");
    const mine = await thread("config_test.go:12");
    fireEvent.click(within(mine).getByRole("button", { name: "Discard" }));
    expect(await within(mine).findByRole("alert")).toHaveTextContent("Failed: wooper-draft: the drafts are busy");
    expect(within(screen.getByRole("region", { name: "Submit review" })).getByText("3 included · 0 left out")).toBeInTheDocument();
    expect(mine).toHaveTextContent("You · draft comment · config_test.go:12 · included");
  }, 30_000);

  it("shows an Ask answer's comment as From Ask, and the confirmation marks it as a vetted AI comment, edited or not, but not the user's own", async () => {
    const confirmSubmit = vi.fn().mockResolvedValue(true);
    const chat = "0a".repeat(16);
    const asked: AskChat = {
      id: chat,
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
      chat: { format: 1, id: chat, status: "idle", items: [], queue: [], queue_held: false, context: null, first_seq: 0, has_older: false, has_newer: false, total: 0 },
    };
    const host = renderWithFakeHost({ ...OPEN, confirmSubmit, shown: { [RUN]: { chats: [asked] } } });
    await thread("config_test.go:18");
    host.changeFromElsewhere(RUN, "add", "internal/cacheconfig/config_test.go", "RIGHT", "12", "Why a second bound?");
    host.changeFromElsewhere(RUN, "add", "internal/cacheconfig/config_test.go", "RIGHT", "13", "It caps retries.", "--from-chat", chat);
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

  it("shows wooper-draft's refusal in the thread and keeps the editor open", async () => {
    renderWithFakeHost(OPEN);
    const nit = await thread("config_test.go:18");
    fireEvent.click(within(nit).getByRole("button", { name: "Edit" }));
    fireEvent.input(within(nit).getByRole("textbox", { name: "Comment" }), { target: { value: "  " } });
    fireEvent.click(within(nit).getByRole("button", { name: "Save" }));
    expect(await within(nit).findByRole("alert")).toHaveTextContent(
      "wooper-draft: the text is empty; to drop the comment, leave the finding out",
    );
    expect(within(nit).getByRole("textbox", { name: "Comment" })).toHaveValue("  ");
  }, 30_000);

  it("asks the host to submit, which confirms first, and locks the review once it posted", async () => {
    const confirmSubmit = vi.fn().mockResolvedValueOnce(false).mockResolvedValueOnce(true);
    const host = renderWithFakeHost({ ...OPEN, confirmSubmit });
    await thread("config_test.go:18");
    const bar = screen.getByRole("region", { name: "Submit review" });
    fireEvent.click(within(bar).getByRole("button", { name: "Submit review" }));
    // A cancelled confirmation is the user's own choice, so the bar says nothing of it.
    await waitFor(() => expect(confirmSubmit).toHaveBeenCalledTimes(1));
    const submit = await enabled(() => within(bar).getByRole("button", { name: "Submit review" }));
    expect(within(bar.parentElement!).queryByRole("alert")).not.toBeInTheDocument();
    expect(screen.queryByText(/confirmation was cancelled/)).not.toBeInTheDocument();

    fireEvent.click(submit);
    expect(await approved("example-org/widgets#101")).toBeInTheDocument();
    // The page passes the run ID alone; Prompting Time adds --print and --expect for its confirmation.
    expect(host.calls("submit")).toEqual([[RUN], [RUN]]);
    // The confirmation showed wooper-submit's request: both nits, as one approval.
    const shown = confirmSubmit.mock.calls[1][0] as string;
    const request = JSON.parse(shown.slice(shown.indexOf("{")));
    expect(request.event).toBe("APPROVE");
    expect(request.body).toBe("Pre-approving to unblock");
    expect(request.comments.map((c: { line: number }) => c.line)).toEqual([18, 43]);
    expect(request.comments[0].body).toMatch(/^AI comment \(vetted\)\n\n\*\*nit:\*\* /);
    // Opened again, the review takes no more changes.
    host.open(`/reviews/${RUN}`);
    // Its bar shows the review as posted, with its message to edit, in place of Submit review.
    const again = await screen.findByRole("region", { name: "Submit review" }, SLOW);
    const posted = await within(again).findByRole("region", { name: "Your review on GitHub" }, SLOW);
    expect(posted).toHaveTextContent("Approved");
    expect(posted).toHaveTextContent("Pre-approving to unblock");
    expect(within(posted).getByRole("button", { name: "Edit message" })).toBeInTheDocument();
    expect(within(again).queryByRole("button", { name: "Submit review" })).not.toBeInTheDocument();
    const locked = await thread("config_test.go:18");
    expect(within(locked).getByRole("button", { name: "Leave out" })).toBeDisabled();
    expect(within(locked).getByRole("button", { name: "Edit" })).toBeDisabled();
    expect(within(locked).getByRole("button", { name: "Leave out" })).toHaveAccessibleDescription("The review was submitted, so its drafts no longer change.");
  }, 30_000);

  it("names each @-mention wooper-submit refused, says backticks fix a handle that isn't a person, and posts once the user presses Post anyway", async () => {
    const confirmSubmit = vi.fn().mockResolvedValue(true);
    const host = renderWithFakeHost({ ...OPEN, confirmSubmit });
    const nit = await thread("config_test.go:18");
    fireEvent.click(within(nit).getByRole("button", { name: "Edit" }));
    fireEvent.input(within(nit).getByRole("textbox", { name: "Comment" }), { target: { value: "**nit:** @sam owns this test." } });
    fireEvent.click(within(nit).getByRole("button", { name: "Save" }));
    await waitFor(() => expect(within(nit).queryByRole("textbox", { name: "Comment" })).not.toBeInTheDocument());
    const bar = screen.getByRole("region", { name: "Submit review" });
    // Nothing shows until a submit comes back refused.
    expect(within(bar).queryByRole("button", { name: "Post anyway" })).not.toBeInTheDocument();

    fireEvent.click(within(bar).getByRole("button", { name: "Submit review" }));
    // The bar names each handle and where it is, and says how to keep one from notifying anyone.
    expect(await within(bar).findByText(/Posting would notify these people or teams on GitHub:/)).toBeInTheDocument();
    expect(within(bar).getByRole("listitem")).toHaveTextContent(/^@sam in the comment on internal\/cacheconfig\/config_test\.go:18$/);
    expect(within(bar).getByText(/put it in backticks in its comment, and GitHub won't notify anyone\.$/)).toBeInTheDocument();
    // Post anyway stands in for Submit review while the refusal shows.
    expect(within(bar).queryByRole("button", { name: "Submit review" })).not.toBeInTheDocument();
    // The refusal is not repeated as an error.
    expect(within(bar).queryByRole("alert")).not.toBeInTheDocument();
    expect(within(bar).queryByRole("button", { name: "Approve anyway" })).not.toBeInTheDocument();
    fireEvent.click(await enabled(() => within(bar).getByRole("button", { name: "Post anyway" })));
    expect(await approved("example-org/widgets#101")).toBeInTheDocument();
    expect(host.refusals).toEqual([12]);
    expect(host.calls("submit")).toEqual([[RUN], [RUN, "--allow-mentions"]]);
    expect(confirmSubmit).toHaveBeenCalledTimes(1);
    expect(within(bar).queryByRole("button", { name: "Post anyway" })).not.toBeInTheDocument();
  }, 30_000);

  it("asks before approving a run that is not safe to approve, then sends the mentions after their refusal", async () => {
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
    expect(await within(bar).findByText(/Wooper flagged /)).toBeInTheDocument();
    // The buttons ask what to do, in place of Submit review and of a question line.
    expect(within(bar).queryByText(/Approve anyway, or post as a comment\?/)).not.toBeInTheDocument();
    expect(within(bar).queryByRole("button", { name: "Submit review" })).not.toBeInTheDocument();
    expect(host.calls("submit")).toEqual([]);
    fireEvent.click(await enabled(() => within(bar).getByRole("button", { name: "Approve anyway" })));
    fireEvent.click(await enabled(() => within(bar).getByRole("button", { name: "Post anyway" })));
    expect(await approved("example-org/widgets#107")).toBeInTheDocument();
    expect(host.refusals).toEqual([12]);
    expect(host.calls("submit")).toEqual([[newest, "--approve-anyway"], [newest, "--approve-anyway", "--allow-mentions"]]);
  }, 30_000);

  it("drops the question before an approval that is not safe once the user chooses Comment", async () => {
    const newest = "20310727T011502Z-107";
    const host = renderWithFakeHost({ openOnReady: `/reviews/${newest}`, confirmSubmit: () => true });
    const bar = await screen.findByRole("region", { name: "Submit review" }, SLOW);
    fireEvent.click(within(bar).getByRole("radio", { name: "Approve" }));
    await waitFor(() => expect(within(bar).getByRole("radio", { name: "Approve" })).toBeChecked());
    fireEvent.click(await enabled(() => within(bar).getByRole("button", { name: "Submit review" })));
    expect(await within(bar).findByText(/Wooper flagged /)).toBeInTheDocument();
    expect(within(bar).queryByRole("button", { name: "Submit review" })).not.toBeInTheDocument();

    fireEvent.click(await enabled(() => within(bar).getByRole("radio", { name: "Comment" })));
    await waitFor(() => expect(within(bar).getByRole("radio", { name: "Comment" })).toBeChecked());
    expect(within(bar).queryByText(/Wooper flagged /)).not.toBeInTheDocument();
    expect(within(bar).queryByRole("button", { name: "Approve anyway" })).not.toBeInTheDocument();
    // Submit review comes back with the choice.
    await enabled(() => within(bar).getByRole("button", { name: "Submit review" }));
    expect(host.calls("submit")).toEqual([]);
  }, 30_000);

  it("names the included comments outside the PR's change when wooper-submit refuses them, and submits once they're left out", async () => {
    const confirmSubmit = vi.fn().mockResolvedValue(true);
    // Finding 2 moved to line 30 of config_test.go, which the PR leaves alone, so the review run marked it outside the diff.
    const findings = reviewRecords().find((record) => record.run_id === RUN)!.findings!;
    const moved = { ...findings, findings: findings.findings.map((f) => (f.id === "2" ? { ...f, line: 30, in_diff: false } : f)) };
    const host = renderWithFakeHost({ ...OPEN, confirmSubmit, shown: { [RUN]: { findings: moved } } });
    const outside = await thread("config_test.go:30");
    const bar = screen.getByRole("region", { name: "Submit review" });
    // The approval the safe run starts as leaves it out, since GitHub would refuse it, and its card says why.
    expect(outside).toHaveTextContent("Wooper's draft comment · nit · config_test.go:30 · left out: line isn't in the PR's diff");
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
    expect(within(bar).queryByRole("button", { name: "Post anyway" })).not.toBeInTheDocument();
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
    // It goes back to the list, which says it posted.
    expect(await screen.findByText(/^Posted review for example-org\/widgets#\d+\.$/, {}, SLOW)).toBeInTheDocument();
    // The confirmation showed wooper-submit's request: the message alone, as a comment review.
    const shown = confirmSubmit.mock.calls[0][0] as string;
    const request = JSON.parse(shown.slice(shown.indexOf("{")));
    expect([request.event, request.body, request.comments]).toEqual(["COMMENT", "Thanks, nothing from me.", []]);
  }, 30_000);

  it("keeps a half-typed draft when the diff rebuilds", async () => {
    const shown: Record<string, Partial<Shown>> = {};
    const host = renderWithFakeHost({ ...OPEN, shown });
    const first = await thread("config_test.go:18");
    fireEvent.click(within(first).getByRole("button", { name: "Edit" }));
    const editor = within(first).getByRole("textbox", { name: "Comment" }) as HTMLTextAreaElement;
    fireEvent.input(editor, { target: { value: "**nit:** half-typed" } });
    // While the focus is in a box with text, re-reads wait (typing.test.tsx); here it left the box,
    // after the frame in which the editor takes it.
    await new Promise((resolve) => requestAnimationFrame(resolve));
    editor.blur();
    const slot = first.closest("[data-annotation-slot]");

    // A file of the run changed, so the page reads the review again, and a change from a terminal,
    // which the page reads as the drafts alone. Neither changes what the diff shows, so it keeps its elements.
    host.changed([`runs/${RUN}/findings.json`]);
    await waitFor(() => expect(host.reviewCalls()).toHaveLength(2));
    host.changeFromElsewhere(RUN, "leave-out", "2");
    await waitFor(() => expect(within(screen.getByRole("region", { name: "Submit review" })).getByText("1 included · 1 left out")).toBeInTheDocument());
    expect(slot).toBeInTheDocument();
    // The file's patch changes, so the diff draws it anew, and Pierre builds every thread's element anew;
    // then a switch to one column.
    const patch = reviewRecords().find((record) => record.run_id === RUN)!.patch!;
    shown[RUN] = { diff: patch.replace("// Validate must run before Open dials the cache.", "// Validate runs before Open dials the cache.") };
    expect(shown[RUN].diff).not.toBe(patch);
    host.changed([`runs/${RUN}/diff.patch`]);
    await waitFor(() => expect(slot).not.toBeInTheDocument(), SLOW);
    fireEvent.click(screen.getByRole("button", { name: "Unified" }));

    const again = await thread("config_test.go:18");
    expect(again).toBe(first);
    expect(within(again).getByRole("textbox", { name: "Comment" })).toBe(editor);
    expect(editor.value).toBe("**nit:** half-typed");
    expect(again.closest("[data-annotation-slot]")).not.toBe(slot);
  }, 30_000);

  it("parks and removes the review from its header, and undoes either", async () => {
    const host = renderWithFakeHost(OPEN);
    await thread("config_test.go:18");
    // Remove, which takes the review off the lists, comes after the actions that keep it there.
    const actions = [...document.querySelectorAll(".w-review-header-bar button")].map((button) => button.textContent).filter((text) => ["Park", "Rerun review", "Remove"].includes(text!));
    expect(actions).toEqual(["Park", "Rerun review", "Remove"]);
    fireEvent.click(await screen.findByRole("button", { name: "Park" }));
    expect(await screen.findByText("Parked")).toBeInTheDocument();
    fireEvent.click(await enabled(() => screen.getByRole("button", { name: "Undo" })));
    expect(await screen.findByRole("button", { name: "Park" })).toBeInTheDocument();
    expect(host.calls("park")).toEqual([[RUN], [RUN, "--undo"]]);

    fireEvent.click(await enabled(() => screen.getByRole("button", { name: "Remove" })));
    const banner = await screen.findByRole("note");
    expect(banner).toHaveTextContent("Removed from your lists");
    // A removed review can't be parked or removed again, only restored.
    expect(screen.queryByRole("button", { name: "Park" })).not.toBeInTheDocument();
    fireEvent.click(await enabled(() => within(banner).getByRole("button", { name: "Restore" })));
    await waitFor(() => expect(screen.queryByRole("note")).not.toBeInTheDocument());
    expect(host.calls("remove")).toEqual([[RUN], [RUN, "--undo"]]);
  }, 30_000);

  it("holds the action buttons after an action, also on the review Prompting Time opens next", async () => {
    const host = renderWithFakeHost(OPEN);
    await thread("config_test.go:18");
    fireEvent.click(await screen.findByRole("button", { name: "Park" }));
    expect(await screen.findByText("Parked")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Undo" })).toBeDisabled();
    expect(within(screen.getByRole("region", { name: "Submit review" })).getByRole("button", { name: "Submit review" })).toBeDisabled();
    // Prompting Time opens the next review under Needs you, since the park moved this one to Parked, and
    // a second click meant for Park must not rerun it.
    host.open("/reviews/20310727T005510Z-109");
    const rerun = await screen.findByRole("button", { name: "Rerun review" });
    expect(rerun).toBeDisabled();
    fireEvent.click(rerun);
    await enabled(() => screen.getByRole("button", { name: "Rerun review" }));
    expect(host.calls("rerun")).toEqual([]);
  });

  it("parks a review that still runs, which stops it", async () => {
    const running = "20310727T014000Z-120";
    const host = renderWithFakeHost({ openOnReady: `/reviews/${running}` });
    expect(await screen.findByRole("heading", { name: "Reviewing…" })).toBeInTheDocument();
    fireEvent.click(await screen.findByRole("button", { name: "Park" }));
    expect(await screen.findByText("Parked")).toBeInTheDocument();
    expect(host.calls("park")).toEqual([[running]]);
    // Remove still waits for the review to end.
    expect(screen.queryByRole("button", { name: "Remove" })).not.toBeInTheDocument();
  });

  it("opens the pull request on GitHub through the host when its repo#number in the header is clicked", async () => {
    const host = renderWithFakeHost(OPEN);
    const link = await screen.findByRole("link", { name: "widgets#101" });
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
    const link = await screen.findByRole("link", { name: "widgets#101" });
    expect(link).toHaveAttribute("href", "https://github.com/example-org/widgets/pull/101");

    host.open("/reviews/20310727T005510Z-109");
    fireEvent.click(await screen.findByRole("link", { name: "gadgets#109" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Failed: Wooper's manifest does not list https://gist.github.com in page.open_urls, so Prompting Time did not open it.",
    );
    expect(host.opened).toEqual([]);
  });

  it("shows a failed review: why it failed, Ask why, and Rerun review", async () => {
    const failed = "20310727T005510Z-109";
    const host = renderWithFakeHost({ openOnReady: `/reviews/${failed}` });
    expect(await screen.findByRole("heading", { name: "Review failed" })).toBeInTheDocument();
    expect(screen.getByText("The review agent left no usable findings")).toBeInTheDocument();
    expect(screen.getByLabelText("Why it failed")).toHaveTextContent("the review run exited 0 without findings");
    // The header names the PR once; the card under it says why, in the text's color, not all in red.
    expect(screen.getAllByText("keep only shared types in domain")).toHaveLength(1);
    const removeCss = usePageCss();
    expect(getComputedStyle(screen.getByText("The review agent left no usable findings")).color).not.toContain("--s-error");
    removeCss();

    fireEvent.click(screen.getByRole("button", { name: "Ask why" }));
    fireEvent.input(screen.getByRole("textbox", { name: "Question" }), { target: { value: "Did it run out of time?" } });
    fireEvent.click(screen.getByRole("button", { name: "Ask" }));
    expect(await screen.findByText(/about: Did it run out of time\?/)).toBeInTheDocument();
    expect(host.calls("ask")).toEqual([[failed, "Did it run out of time?", "--json"]]);

    fireEvent.click(await enabled(() => screen.getByRole("button", { name: "Rerun review" })));
    // The line says at once that the rerun is starting, then that it waits for a slot, with no Check
    // now, since wooper run starts it without a round; the card says how it starts.
    expect(getStatus()).toHaveTextContent("Starting a rerun…");
    await waitFor(() => expect(getStatus()).toHaveTextContent(/^Queued a rerun; it starts as a slot frees\.$/));
    expect(screen.queryByRole("button", { name: "Check now" })).not.toBeInTheDocument();
    expect(await screen.findByText("Rerun queued · starts next")).toBeInTheDocument();
    expect(host.calls("check")).toEqual([]);
    expect(host.calls("rerun")).toEqual([[failed]]);
  });

  it("shows a failed setup script's last lines and where its whole log is", async () => {
    const failed = "20310727T005510Z-109";
    const log = "/state/runs/20310727T005510Z-109/setup.log";
    renderWithFakeHost({
      openOnReady: `/reviews/${failed}`,
      shown: {
        [failed]: {
          failure: `/config/setup.sh failed: exit status 1\n\nThe last lines of ${log}, which holds all it printed:\n{"msg":"server failed","error":"invalid database TLS mode \\"\\""}\nexit status 1\n`,
          failure_log: log,
          cause: { id: "setup_failed", summary: "The repo's setup script failed", scope: "all" },
        },
      },
    });
    expect(await screen.findByRole("heading", { name: "Review failed" })).toBeInTheDocument();
    expect(screen.getByLabelText("Why it failed")).toHaveTextContent('invalid database TLS mode \\"\\"');
    expect(screen.getByText(log)).toBeInTheDocument();
  });

  it("shows where a review's whole error output is when it stopped at an unexpected error", async () => {
    const failed = "20310727T005510Z-109";
    const log = "/state/runs/20310727T005510Z-109/wooper-review.log";
    renderWithFakeHost({
      openOnReady: `/reviews/${failed}`,
      shown: {
        [failed]: {
          failure: `the review stopped at an unexpected error; see wooper-review's error output\n\nThe last lines of ${log}, which holds all it printed:\nfatal: unable to access 'https://github.com/sample-org/gadgets.git/'\n`,
          failure_log: log,
          cause: { id: "unknown", summary: "The review stopped unexpectedly", scope: "pr" },
        },
      },
    });
    expect(await screen.findByRole("heading", { name: "Review failed" })).toBeInTheDocument();
    expect(screen.getByLabelText("Why it failed")).toHaveTextContent("fatal: unable to access");
    expect(screen.getByText(log)).toBeInTheDocument();
  });

  it("shows a review of a PR GitHub merged before it started as nothing to review, not as failed", async () => {
    const merged = "20310727T005510Z-109";
    renderWithFakeHost({
      openOnReady: `/reviews/${merged}`,
      shown: {
        [merged]: {
          outcome: "not_reviewed",
          nothing_to_review: "Merged before the review started · nothing to review",
          failure: null,
          failure_log: null,
          cause: null,
        },
      },
    });
    expect(await screen.findByRole("heading", { name: "Merged before the review started · nothing to review" })).toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: "Review failed" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Ask why" })).not.toBeInTheDocument();
  });

  it("links a review that waits to the cause that stops every review, and the cause back to it", async () => {
    const waits = "20310727T013000Z-115";
    renderWithFakeHost({ openOnReady: `/reviews/${waits}` });
    expect(await screen.findByRole("heading", { name: "Waiting · Docker isn't running" })).toBeInTheDocument();
    fireEvent.click(await screen.findByRole("button", { name: "See all 1 review waiting" }));
    expect(await screen.findByRole("heading", { name: "Docker isn't running" })).toBeInTheDocument();
    const held = screen.getByRole("list", { name: "Reviews it holds back" });
    fireEvent.click(within(held).getByRole("button", { name: /widgets#115/ }));
    expect(await screen.findByRole("heading", { name: "Waiting · Docker isn't running" })).toBeInTheDocument();
  });

  it("opens each route Prompting Time sends, such as a blocker's", async () => {
    const host = renderWithFakeHost(OPEN);
    await thread("config_test.go:18");
    host.open("/causes/docker_unavailable");
    expect(await screen.findByRole("heading", { name: "Docker isn't running" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Check now" }));
    await waitFor(() => expect(host.calls("check")).toEqual([[]]));
  });

  it("shows an earlier version read-only, and new commits since the newest", async () => {
    renderWithFakeHost({ openOnReady: "/reviews/20310726T120000Z-107" });
    const note = await screen.findByText(/Review 1 of 2, read-only/);
    expect(screen.queryByRole("button", { name: "Park" })).not.toBeInTheDocument();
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
    expect([host.reviewCalls().length, host.calls("draft").length]).toEqual([1, 0]);
    host.changed(null);
    await waitFor(() => expect(host.reviewCalls()).toHaveLength(2));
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
