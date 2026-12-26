import { screen, waitFor, within } from "@testing-library/dom";
import { describe, expect, it, vi } from "vitest";
import { NAME_RUN } from "../fixtures";
import type { AskChat } from "../protocol";
import { fireEvent, openReview, walkthrough } from "../test/review";

// The Ask panel's conversations, every one the user starts: Ask conversations on eevee-chat
// (src/ask_chat.rs), which AgentChat draws from the chat wooper show reads, and whose actions are
// wooper ask --chat, with answers to what the agent asks confirmed (answer-approval --chat).

const RUN = NAME_RUN;
const panel = () => screen.queryByRole("complementary", { name: "Ask about this PR" });
const askBox = () => within(panel()!).getByRole("textbox", { name: "Question" });

function gate() {
  let open!: () => void;
  const promise = new Promise<void>((resolve) => (open = resolve));
  return { promise, open };
}

/** Opens the panel on a new question about the whole PR and asks `text`. */
async function ask(text: string) {
  await walkthrough();
  fireEvent.click(screen.getByRole("button", { name: "Ask · PR · A" }));
  fireEvent.input(askBox(), { target: { value: text } });
  fireEvent.click(within(panel()!).getByRole("button", { name: /^(Ask|Asking…)/ }));
}

describe("an Ask conversation on eevee-chat", () => {
  it("starts with the question, shows the answer in AgentChat, and its follow-up goes to the chat", async () => {
    const host = openReview(RUN, {}, { answer: (question) => `Answer to ${question}` });
    await ask("Who calls ValidateName?");
    await within(panel()!).findByText("Answer to Who calls ValidateName?", undefined, { timeout: 15_000 });
    expect(host.calls("ask")[0]).toEqual([RUN, "Who calls ValidateName?", "--json"]);
    // AgentChat's own composer sends the follow-up to the same chat.
    const composer = within(panel()!).getByRole("textbox");
    fireEvent.input(composer, { target: { value: "And from the API?" } });
    fireEvent.keyDown(composer, { key: "Enter" });
    await within(panel()!).findByText("Answer to And from the API?", undefined, { timeout: 15_000 });
    const chat = host.calls("ask")[1];
    expect(chat.slice(0, 2)).toEqual([RUN, "--chat"]);
    expect(chat.slice(3)).toEqual(["And from the API?"]);
  }, 30_000);

  it("stops the running turn and holds the queue", async () => {
    const asked = gate();
    const host = openReview(RUN, {}, { wait: (action) => (action === "ask" ? asked.promise : undefined) });
    await ask("A slow one");
    const stop = await within(panel()!).findByRole("button", { name: /Stop/ }, { timeout: 15_000 });
    fireEvent.click(stop);
    await waitFor(() => expect(host.calls("ask").at(-1)?.at(-1)).toBe("--stop"));
    await waitFor(() => expect(within(panel()!).queryByRole("button", { name: /Stop/ })).toBeNull());
    asked.open();
  }, 30_000);

  it("answers what the agent asks only through Prompting Time's confirmation, which names the review", async () => {
    const confirmApproval = vi.fn().mockResolvedValue(true);
    const host = openReview(RUN, {}, { chatApproval: () => true, confirmApproval, answer: () => "Tests pass." });
    await ask("Run the tests");
    const allow = await within(panel()!).findByRole("button", { name: "Allow" }, { timeout: 15_000 });
    fireEvent.click(allow);
    await waitFor(() => expect(confirmApproval).toHaveBeenCalledTimes(1));
    const shown = JSON.parse(confirmApproval.mock.calls[0][0] as string) as { chat: string };
    expect(shown.chat).toMatch(/^Wooper review: /);
    const answered = host.calls("answer-approval")[0];
    expect([answered[0], answered[2], answered[3]]).toEqual([RUN, "allow", "--chat"]);
    await within(panel()!).findByText("Tests pass.", undefined, { timeout: 15_000 });
  }, 30_000);

  it("lists the review's chats under Other conversations, and opens on one whose turn runs", async () => {
    const chat = (id: string, text: string, status: AskChat["chat"]["status"]): AskChat => ({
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
      chat: { format: 1, id, status, items: [{ kind: "user", id: "u", text, at: 0 }], queue: [], queue_held: false, context: null, first_seq: 0, has_older: false, has_newer: false, total: 1 },
    });
    openReview(RUN, { chats: [chat("a".repeat(32), "An old question", "idle"), chat("b".repeat(32), "Still running", "running")] });
    await walkthrough();
    await waitFor(() => expect(panel()).toBeTruthy(), { timeout: 15_000 });
    expect(panel()).toHaveTextContent("Still running");
    expect(panel()).toHaveTextContent("Other conversations · 1");
    fireEvent.click(within(panel()!).getByRole("button", { name: /An old question/ }));
    expect(panel()).toHaveTextContent("Other conversations · 1");
    expect(within(panel()!).getByRole("button", { name: /Still running/ })).toBeInTheDocument();
  }, 30_000);

  it("draws a long chat's newest items, and reads the ones before them as the reader asks", async () => {
    const id = "c".repeat(32);
    const items: AskChat["chat"]["items"] = Array.from({ length: 60 }, (_, i) => [
      { kind: "user" as const, id: `u${i}`, text: `Question ${i + 1}`, at: i },
      { kind: "assistant" as const, id: `a${i}`, text: `Answer ${i + 1}`, at: i, streaming: false },
    ]).flat();
    const long: AskChat = {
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
      chat: { format: 1, id, status: "running", items, queue: [], queue_held: false, context: null, first_seq: 0, has_older: false, has_newer: false, total: items.length },
    };
    const host = openReview(RUN, { chats: [long] });
    await walkthrough();
    await waitFor(() => expect(panel()).toHaveTextContent("Question 60"), { timeout: 15_000 });
    // Wooper sent the newest 80 of its 120 items, from Question 21's.
    const question = (n: number) => within(panel()!).queryByText(`Question ${n}`);
    await waitFor(() => expect(question(21)).not.toBeNull());
    expect(question(20)).toBeNull();
    // Scrolled to the top, or with Show older messages, the page reads the 80 before them.
    await waitFor(
      () => {
        const older = within(panel()!).queryByRole("button", { name: /Show older messages/ });
        if (older) fireEvent.click(older);
        expect(question(1)).not.toBeNull();
      },
      { timeout: 15_000 },
    );
    expect(host.calls("show-review")).toContainEqual([RUN, "--asks", "--chat", id, "--before", "40"]);
    expect(panel()).toHaveTextContent("Question 60");
  }, 30_000);
});

describe("an Ask conversation's composer", () => {
  const PLAIN = "d".repeat(32);
  const SWARM = "e".repeat(32);
  const OLD = "f".repeat(32);
  /** A chat of the review that asked `text` and got an answer, its context 120k of 200k tokens. */
  const chat = (id: string, text: string, more: Partial<AskChat> = {}): AskChat => ({
    id,
    run_id: RUN,
    agent: "claude",
    ai: "claude",
    choice: { ai: "claude", model: "opus", effort: "high" },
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
        { kind: "user", id: `${id}-u`, text, at: 0 },
        { kind: "assistant", id: `${id}-a`, text: `Answer to ${text}`, streaming: false },
      ],
      queue: [],
      queue_held: false,
      context: { used: 120_000, window: 200_000, compacts_at: 160_000, last_turn: null, turns_total: { input: 0, cache_read: 0, cache_write: 0, output: 0 } },
      first_seq: 0,
      has_older: false,
      has_newer: false,
      total: 2,
    },
    ...more,
  });
  /** Opens the Ask panel and the conversation Other conversations names `name`. */
  async function openChat(name: RegExp) {
    await walkthrough();
    fireEvent.click(screen.getByRole("button", { name: "Ask · PR · A" }));
    const others = await within(panel()!).findByText(/^Other conversations/, undefined, { timeout: 15_000 });
    fireEvent.click(others);
    fireEvent.click(within(panel()!).getByRole("button", { name }));
    await within(panel()!).findByText(/^Answer to/, undefined, { timeout: 15_000 });
  }
  const picker = () => within(panel()!).queryByRole("button", { name: /^Agent: / });
  const ring = () => within(panel()!).queryByRole("button", { name: /^Context: / });
  /** The level chip, which no click changes, so no button: its words with what they let the agent do as the tooltip, read as `label`. */
  const levelChip = (label: string) => {
    const chip = within(panel()!).getByText(label).closest<HTMLElement>(".sc-composer-chip")!;
    expect(chip.tagName).toBe("SPAN");
    return chip;
  };

  it("a plain Ask conversation shows the picker, ring, and level chip; a swarm chat shows no picker", async () => {
    openReview(RUN, { chats: [chat(PLAIN, "Who calls ValidateName?"), chat(SWARM, "Break it", { kind: "swarm", angle: "inputs" })] });
    await openChat(/Who calls ValidateName/);
    // The picker by Send names the model, the ring how full the context is, the chip how the agent runs.
    await waitFor(() => expect(picker()).toHaveTextContent(/^Opus 5\.5 High$/));
    expect(ring()).toBeInTheDocument();
    const chip = levelChip("Permissions: Auto");
    expect(chip.getAttribute("title")).toMatch(/Claude Code's auto mode/);
    // A job keeps the model it started with: the ring and the chip, but no picker.
    fireEvent.click(within(panel()!).getByText(/^Other conversations/));
    fireEvent.click(within(panel()!).getByRole("button", { name: /Swarm · Edge-case inputs/ }));
    await waitFor(() => expect(panel()).toHaveTextContent("Answer to Break it"));
    expect(picker()).toBeNull();
    expect(ring()).toBeInTheDocument();
    expect(levelChip("Permissions: Auto")).toBeInTheDocument();
  }, 30_000);

  it("choosing a model calls ask-choose with the chat", async () => {
    const host = openReview(RUN, { chats: [chat(PLAIN, "Who calls ValidateName?")] });
    await openChat(/Who calls ValidateName/);
    await waitFor(() => expect(picker()).toHaveTextContent(/^Opus 5\.5 High$/));
    expect(host.calls("ask-choices")).toContainEqual(["claude"]);
    fireEvent.click(picker()!);
    const menu = await screen.findByRole("menu");
    fireEvent.click(within(menu).getByRole("menuitemradio", { name: "Sonnet 5" }));
    await waitFor(() => expect(host.calls("ask-choose")).toHaveLength(1));
    const [run, flag, id, choice] = host.calls("ask-choose")[0];
    expect([run, flag, id]).toEqual([RUN, "--chat", PLAIN]);
    expect(JSON.parse(choice)).toMatchObject({ ai: "claude", model: "sonnet" });
    // The chat as Wooper read it again shows the model it runs from its next message.
    await waitFor(() => expect(picker()).toHaveTextContent(/^Sonnet 5/));
  }, 30_000);

  it("the picker's Default row names Wooper's ask model for the chat's AI", async () => {
    openReview(RUN, { chats: [chat(PLAIN, "Who calls ValidateName?", { choice: { ai: "claude" } })], ask_models: { claude: "review-model", devin: "devin-review-model" } });
    await openChat(/Who calls ValidateName/);
    // A chat that chose no model runs on Wooper's ask model, which the face and the Default row name.
    await waitFor(() => expect(picker()).toHaveTextContent(/^Wooper's ask model$/));
    fireEvent.click(picker()!);
    const menu = await screen.findByRole("menu");
    const row = within(menu).getByRole("menuitemradio", { name: /^Wooper's ask model/ });
    expect(row).toHaveTextContent("review-model");
    expect(row).toHaveAttribute("aria-checked", "true");
  }, 30_000);

  it("for an AI the config names no ask model for, the picker's Default row is the AI's own default", async () => {
    openReview(RUN, { chats: [chat(PLAIN, "Who calls ValidateName?", { agent: "codex", ai: "codex", choice: { ai: "codex" } })], ask_models: { claude: "review-model" } });
    await openChat(/Who calls ValidateName/);
    await waitFor(() => expect(picker()).toHaveTextContent(/^Default model$/));
    fireEvent.click(picker()!);
    const menu = await screen.findByRole("menu");
    expect(within(menu).queryByRole("menuitemradio", { name: /^Wooper's ask model/ })).toBeNull();
    expect(within(menu).getByRole("menuitemradio", { name: /^Default/ })).toHaveTextContent("The AI's own default model");
  }, 30_000);

  it("choosing another AI makes it the next conversation's and opens a new question on it", async () => {
    const host = openReview(RUN, { chats: [chat(PLAIN, "Who calls ValidateName?")] });
    await openChat(/Who calls ValidateName/);
    fireEvent.click((await waitFor(() => picker()))!);
    const menu = await screen.findByRole("menu");
    fireEvent.click(within(menu).getByRole("menuitemradio", { name: "Codex CLI" }));
    await waitFor(() => expect(host.calls("ask-choose")).toEqual([[RUN, JSON.stringify({ ai: "codex" })]]));
    // A new question, whose picker shows the AI it starts on.
    await within(panel()!).findByRole("textbox", { name: "Question" });
    await waitFor(() => expect(picker()?.getAttribute("title")).toMatch(/^Codex/));
  }, 30_000);

  it("after choosing another AI, the menu lists none of the previous AI's models while the new list loads", async () => {
    const codexListed = gate();
    const host = openReview(RUN, {}, { wait: (action, args) => (action === "ask-choices" && args.at(-1) === "codex" ? codexListed.promise : undefined) });
    await walkthrough();
    fireEvent.click(screen.getByRole("button", { name: "Ask · PR · A" }));
    await waitFor(() => expect(host.calls("ask-choices")).toContainEqual(["claude"]));
    fireEvent.click(picker()!);
    // Claude Code's list is in the menu before the AI changes.
    await within(await screen.findByRole("menu")).findByRole("menuitemradio", { name: "Sonnet 5" });
    fireEvent.click(within(screen.getByRole("menu")).getByRole("menuitemradio", { name: "Codex CLI" }));
    await waitFor(() => expect(host.calls("ask-choices")).toContainEqual(["codex"]));
    await waitFor(() => expect(picker()?.getAttribute("title")).toMatch(/^Codex/));
    // Codex's list hasn't come back: a reopened menu shows none of Claude Code's models.
    if (!screen.queryByRole("menu")) fireEvent.click(picker()!);
    const menu = await screen.findByRole("menu");
    expect(within(menu).queryByRole("menuitemradio", { name: "Sonnet 5" })).toBeNull();
    expect(within(menu).queryByRole("menuitemradio", { name: /^Opus 5\.5/ })).toBeNull();
    codexListed.open();
    await waitFor(() => expect(within(screen.getByRole("menu")).queryByRole("menuitemradio", { name: /^GPT-5\.5/ })).not.toBeNull());
  }, 30_000);

  it("a conversation from before Wooper recorded its AI shows the picker for the AI it runs on, and a choice records that AI", async () => {
    const { ai: _, ...old } = chat(OLD, "An old question", { choice: { ai: "claude", model: "opus", effort: "medium" } });
    const host = openReview(RUN, { chats: [old] });
    await openChat(/An old question/);
    await waitFor(() => expect(picker()).toHaveTextContent(/^Opus 5\.5 Medium$/));
    expect(within(panel()!).queryByTitle("Start a new conversation to choose its model")).toBeNull();
    expect(ring()).toBeInTheDocument();
    fireEvent.click(picker()!);
    fireEvent.click(within(await screen.findByRole("menu")).getByRole("menuitemradio", { name: "Sonnet 5" }));
    await waitFor(() => expect(host.calls("ask-choose")).toHaveLength(1));
    const [run, flag, id, choice] = host.calls("ask-choose")[0];
    expect([run, flag, id]).toEqual([RUN, "--chat", OLD]);
    expect(JSON.parse(choice)).toMatchObject({ ai: "claude", model: "sonnet" });
    await waitFor(() => expect(picker()).toHaveTextContent(/^Sonnet 5/));
  }, 30_000);

  it("a conversation whose AI Wooper doesn't know names its agent, and says to start a new one to choose", async () => {
    const { ai: _, choice: __, ...unknown } = chat(OLD, "An old question", { agent: "gemini" });
    openReview(RUN, { chats: [unknown] });
    await openChat(/An old question/);
    expect(picker()).toBeNull();
    expect(within(panel()!).getByText("gemini")).toHaveAttribute("title", "Start a new conversation to choose its model");
  }, 30_000);

  it("an ask on a provider says Full, in the review's sandbox", async () => {
    openReview(RUN, { chats: [chat(PLAIN, "Who calls ValidateName?", { agent: "devin", ai: "devin", choice: { ai: "devin" }, level: "full", place: "provider" })] });
    await openChat(/Who calls ValidateName/);
    const chip = levelChip("Permissions: Full, in the review's sandbox");
    expect(chip.getAttribute("title")).toMatch(/no GitHub login/);
    expect(chip.getAttribute("title")).toMatch(/work network/);
  }, 30_000);

  it("on this Mac names each AI's ask mode: Smart for Devin, Workspace for Codex", async () => {
    openReview(RUN, {
      chats: [
        chat(PLAIN, "On Devin", { agent: "devin", ai: "devin", choice: { ai: "devin" } }),
        chat(SWARM, "On Codex", { agent: "codex", ai: "codex", choice: { ai: "codex" } }),
      ],
    });
    await openChat(/On Devin/);
    expect(levelChip("Permissions: Smart").getAttribute("title")).toMatch(/Devin's smart mode/);
    fireEvent.click(within(panel()!).getByText(/^Other conversations/));
    fireEvent.click(within(panel()!).getByRole("button", { name: /On Codex/ }));
    await waitFor(() => expect(levelChip("Permissions: Workspace").getAttribute("title")).toMatch(/Codex's workspace-write sandbox/));
  }, 30_000);
});
