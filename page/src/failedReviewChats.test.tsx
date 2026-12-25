import { screen, waitFor, within } from "@testing-library/dom";
import { fireEvent } from "./test/review";
import { describe, expect, it, vi } from "vitest";
import type { AskChat } from "./protocol";
import { renderWithFakeHost } from "./test/connect";

// Ask why on a failed review is an Ask conversation on eevee-chat (src/ask_chat.rs), as the Ask
// panel's questions are: the failed review's screen draws the review's chats with AgentChat, so their
// answers stay when the user comes back, and Stop and the agent's approvals work there.

const FAILED = "20310727T005510Z-109";
const SLOW = { timeout: 15_000 };

/** A chat of the failed review whose items are `items`, idle. */
function chat(id: string, items: AskChat["chat"]["items"]): AskChat {
  return {
    id,
    run_id: FAILED,
    agent: "claude",
    choice: { ai: "claude" },
    level: "auto",
    place: "mac",
    quote: null,
    from: null,
    finding: null,
    started_at: "2031-07-27T01:00:00Z",
    context: "Wooper review: sample-org/gadgets#109",
    chat: { format: 1, id, status: "idle", items, queue: [], queue_held: false, context: null, first_seq: 0, has_older: false, has_newer: false, total: items.length },
  };
}

const answered = (question: string, answer: string, note?: string): AskChat["chat"]["items"] => [
  { kind: "user", id: "u1", text: question, at: 1 },
  { kind: "assistant", id: "a1", text: answer, streaming: false },
  { kind: "ended", id: "e1", reason: "completed", error: null },
  ...(note ? [{ kind: "note" as const, id: "n1", text: note }] : []),
];

const failedHeading = () => screen.findByRole("heading", { name: "Review failed" }, SLOW);

describe("Ask why on a failed review", () => {
  it("shows an Ask why answer from the review's chats, still there after the user opens another screen and comes back", async () => {
    const host = renderWithFakeHost({
      openOnReady: `/reviews/${FAILED}`,
      shown: { [FAILED]: { chats: [chat("1".repeat(32), answered("Did it run out of time?", "It stopped at the 45-minute limit."))] } },
    });
    await failedHeading();
    const conversation = screen.getByRole("region", { name: "Conversation: Did it run out of time?" });
    expect(conversation).toHaveTextContent("It stopped at the 45-minute limit.");
    host.open("/");
    await waitFor(() => expect(screen.queryByRole("heading", { name: "Review failed" })).toBeNull(), SLOW);
    host.open(`/reviews/${FAILED}`);
    await failedHeading();
    expect(await screen.findByText("It stopped at the 45-minute limit.", undefined, SLOW)).toBeInTheDocument();
  }, 30_000);

  it("names a long Ask why by its first question, which the page's newest items no longer hold", async () => {
    // 41 questions and answers, 123 items: wooper show sends the newest 80, and the first question beside them.
    const items = Array.from({ length: 41 }, (_, i) => answered(i === 0 ? "Did it run out of time?" : `And then ${i}?`, `Answer ${i}.`)).flatMap((turn, i) =>
      turn.map((item) => ({ ...item, id: `${item.id}-${i}` })),
    );
    renderWithFakeHost({ openOnReady: `/reviews/${FAILED}`, shown: { [FAILED]: { chats: [chat("3".repeat(32), items)] } } });
    await failedHeading();
    expect(await screen.findByRole("region", { name: "Conversation: Did it run out of time?" }, SLOW)).toHaveTextContent("Answer 40.");
  }, 30_000);

  it("shows an Ask why that wooper run converted from the old format, with its note", async () => {
    const note = "Converted from Wooper's earlier format for Ask conversations; the original is in asks.bak-20311201-101500/ of the review's folder.";
    renderWithFakeHost({
      openOnReady: `/reviews/${FAILED}`,
      shown: { [FAILED]: { chats: [chat("2".repeat(32), answered("Why did this review fail?", "The fetch failed.", note))] } },
    });
    await failedHeading();
    const conversation = screen.getByRole("region", { name: "Conversation: Why did this review fail?" });
    expect(conversation).toHaveTextContent("The fetch failed.");
    expect(conversation).toHaveTextContent("asks.bak-20311201-101500/");
  }, 30_000);

  it("starts a chat, waits for its answer, continues that chat, and answers the agent's approval there through the confirmation", async () => {
    let gate!: () => void;
    const confirmApproval = vi.fn().mockResolvedValue(true);
    const host = renderWithFakeHost({
      openOnReady: `/reviews/${FAILED}`,
      chatApproval: (text) => text.includes("tests"),
      confirmApproval,
      answer: (question) => `Answer to ${question}`,
      wait: (action, args) => (action === "ask" && args[1] === "Did it run out of time?" ? new Promise<void>((go) => (gate = go)) : undefined),
    });
    await failedHeading();
    fireEvent.click(screen.getByRole("button", { name: "Ask why" }));
    fireEvent.input(screen.getByRole("textbox", { name: "Question" }), { target: { value: "Did it run out of time?" } });
    fireEvent.click(screen.getByRole("button", { name: "Ask" }));
    // The form waits for the turn's answer, which the chat shows once it comes.
    expect(await screen.findByRole("button", { name: "Asking…" }, SLOW)).toBeDisabled();
    expect(host.calls("ask")[0]).toEqual([FAILED, "Did it run out of time?", "--json"]);
    gate();
    expect(await screen.findByText("Answer to Did it run out of time?", undefined, SLOW)).toBeInTheDocument();
    await waitFor(() => expect(screen.getByRole("button", { name: "Ask why" })).toBeEnabled());

    // A second Ask why continues the same chat; its agent asks to run the tests, which waits here.
    fireEvent.click(screen.getByRole("button", { name: "Ask why" }));
    fireEvent.input(await screen.findByRole("textbox", { name: "Question" }, SLOW), { target: { value: "Can you run the tests?" } });
    fireEvent.click(screen.getByRole("button", { name: "Ask" }));
    const conversation = await screen.findByRole("region", { name: "Conversation: Did it run out of time?" }, SLOW);
    fireEvent.click(await within(conversation).findByRole("button", { name: "Allow" }, SLOW));
    await waitFor(() => expect(confirmApproval).toHaveBeenCalledTimes(1));
    const sent = host.calls("ask")[1];
    expect([sent[0], sent[1], sent.at(-1)]).toEqual([FAILED, "--chat", "Can you run the tests?"]);
    const answeredApproval = host.calls("answer-approval")[0];
    expect([answeredApproval[0], answeredApproval[2], answeredApproval[3]]).toEqual([FAILED, "allow", "--chat"]);
    expect(await within(conversation).findByText("Answer to Run make test", undefined, SLOW)).toBeInTheDocument();
    expect(screen.getAllByRole("region", { name: /^Conversation: / })).toHaveLength(1);
  }, 30_000);
});
