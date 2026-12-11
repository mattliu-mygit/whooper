import { createEffect, createSignal, For, onSettled, Show, untrack } from "solid-js";
import { StatusLine } from "solid-ditto/chat";
import { SLOW_MS } from "../feedback";
import type { JSX } from "@solidjs/web";
import { Button, Textarea } from "solid-ditto";
import { askStatus, VETTED, type Ask } from "../protocol";
import { askThreads, type PageStore } from "../store";

/*
 * PROTOTYPE: three ways to turn an Ask answer into the review's message, behind a dev switcher
 * (?draft=A|B|C on dev/index.html, which passes it to the page's URL). Each drafts the message with a
 * follow-up ask in the answer's conversation, which writes it in the user's voice under
 * prompts/writing.md's rules, and shows it before anything changes the review:
 *   A  a preview card under the answer, in the Ask panel, with Replace and Append;
 *   B  the answer, or a passage selected in it, dragged onto the review's message box, which shows
 *      Replace and Append targets while it is carried, then the preview under the box; a Move to
 *      message button carries it by click or keyboard to the same targets;
 *   C  a dialog that compares the message now with the message after, side by side.
 * Once the user picks one, the other two and the switcher go.
 */

export type DraftVariant = "A" | "B" | "C";
const VARIANTS: readonly DraftVariant[] = ["A", "B", "C"];
const asked = new URLSearchParams(location.search).get("draft");
export const [draftVariant, setDraftVariant] = createSignal<DraftVariant>(VARIANTS.find((v) => v === asked) ?? "A");

/** How the draft changes the message: replaces it, or goes after it. An empty message takes the draft
 * as it is either way. */
export type How = "replace" | "append";

/** The start of each follow-up that drafts a message, which tells those asks from the user's own. */
export const DRAFT_PREFIX = "Draft my review message from";
export const isDraftAsk = (ask: Ask) => ask.question.startsWith(DRAFT_PREFIX);

/** The follow-up that asks the agent to write `source`'s answer, or the passage of it the user picked,
 * as the review's message. */
export function draftQuestion(source: Ask, passage: string | null): string {
  const from = passage
    ? `this part of your answer to "${source.question}":\n\n${passage
        .trim()
        .split("\n")
        .map((line) => `> ${line}`)
        .join("\n")}`
    : `your answer to "${source.question}".`;
  return `${DRAFT_PREFIX} ${from}\n\nWrite it as me, to the PR's author, as text I can post as it is: no heading, no preamble, and no list of what you checked. Reply with only the message.`;
}

/** The draft the page shows, one at a time: the answer it comes from, the follow-up that drafts it
 * (null when the answer is a draft already), what the user typed over it, and what applying it did. */
interface MessageDraft {
  store: PageStore;
  run: string;
  source: Ask;
  passage: string | null;
  /** Chosen before the draft showed, as by a drop on Replace or Append. */
  how: How | null;
  question: string | null;
  /** The newest ask's number when it asked, so the follow-up is the first newer ask with its question. */
  after: number;
  edited: string | null;
  applied: { how: How; before: string; after: string } | null;
  error: string;
  busy: boolean;
}

const [current, setCurrent] = createSignal<MessageDraft | null>(null);
/** Variant B: the answer the user carries to the message box, by drag or by Move to message. */
export const [carrying, setCarrying] = createSignal<{ store: PageStore; run: string; source: Ask; passage: string | null; byKey: boolean } | null>(null);

const change = (patch: Partial<MessageDraft>) => setCurrent((d) => (d ? { ...d, ...patch } : d));

/** The open review's draft, or null. */
export function draftOf(store: PageStore): MessageDraft | null {
  const d = current();
  return d && d.store === store && d.run === store.state.review?.run_id ? d : null;
}

/** Where the draft is: drafting, with the follow-up once whooper ask saved it; ready, with the text,
 * and why drafting failed when the text is the answer as written; or stopped by the user. */
export type Phase = { kind: "drafting"; ask: Ask | null } | { kind: "ready"; text: string; failed: string | null } | { kind: "stopped" };

const allAsks = (store: PageStore) => askThreads(store.state.shown?.asks ?? [], store.state.asked).flat();

/** The follow-up that drafts d, once whooper ask saved it. */
export function draftAsk(store: PageStore, d: MessageDraft): Ask | null {
  if (d.question === null) return null;
  return allAsks(store).find((a) => a.thread === d.source.thread && a.id > d.after && a.question === d.question) ?? null;
}

export function phase(store: PageStore, d: MessageDraft): Phase {
  const raw = (d.passage ?? d.source.answer ?? "").trim();
  if (d.question === null) return { kind: "ready", text: raw, failed: null };
  const ask = draftAsk(store, d);
  if (!ask) {
    const refused = store.askQueue(d.source.thread)?.refused;
    return refused ? { kind: "ready", text: raw, failed: refused } : { kind: "drafting", ask: null };
  }
  const status = askStatus(ask);
  if (status === "asking") return { kind: "drafting", ask };
  if (status === "stopped") return { kind: "stopped" };
  if (status === "answered" && ask.answer?.trim()) return { kind: "ready", text: ask.answer.trim(), failed: null };
  return { kind: "ready", text: raw, failed: ask.error || (status === "interrupted" ? "the agent stopped before it finished." : "the agent wrote no message.") };
}

/** The message text the draft proposes: what the user typed over it, or the drafted text under the
 * vetted marker, as every AI text in the review's message is. Empty while it drafts. */
export function proposal(store: PageStore, d: MessageDraft): string {
  if (d.edited !== null) return d.edited;
  const now = phase(store, d);
  return now.kind === "ready" ? `${VETTED}\n\n${now.text}` : "";
}

/** The review's message as saved. */
export const savedMessage = (store: PageStore) => store.state.review?.drafts.message ?? "";

/** The message `how` makes of `message` with `text`. */
export const combine = (message: string, text: string, how: How) => (how === "replace" || !message.trim() ? text : `${message.trim()}\n\n${text}`);

/** Starts a draft of the review's message from `source`'s answer, or a passage of it: asks the agent
 * for it as a follow-up in the answer's conversation, unless the answer is a draft already. */
export function startDraft(store: PageStore, source: Ask, passage: string | null = null, how: How | null = null) {
  const run = store.state.review!.run_id;
  const question = isDraftAsk(source) && !passage ? null : draftQuestion(source, passage);
  const after = Math.max(0, ...allAsks(store).map((a) => a.id));
  setCurrent({ store, run, source, passage, how, question, after, edited: null, applied: null, error: "", busy: false });
  if (question !== null) store.followUp(source.thread, question);
}

/** Saves the draft as the review's message, `how` the user chose, after the message writes before it,
 * keeping what the message was for Undo. */
export async function applyDraft(store: PageStore, how: How) {
  const d = draftOf(store);
  if (!d || d.busy) return;
  const text = proposal(store, d).trim();
  if (!text) return;
  change({ busy: true, error: "" });
  let before = "";
  let after = "";
  try {
    await store.changeMessage((message) => {
      before = message;
      after = combine(message, text, how);
      return after;
    });
    change({ busy: false, applied: { how, before, after } });
  } catch (e) {
    change({ busy: false, error: (e as Error).message });
  }
}

/** Puts the message back as it was before the draft, while nothing changed it since, and shows the
 * draft again. */
export async function undoDraft(store: PageStore) {
  const d = draftOf(store);
  const done = d?.applied;
  if (!d || !done || d.busy) return;
  change({ busy: true, error: "" });
  try {
    await store.changeMessage((message) => {
      if (message !== done.after) throw new Error("The message changed since, so Undo would lose that change.");
      return done.before;
    });
    change({ busy: false, applied: null });
  } catch (e) {
    change({ busy: false, error: (e as Error).message });
  }
}

/** Drops the draft; one the agent still writes stops. */
export function cancelDraft(store: PageStore) {
  const d = draftOf(store);
  if (!d) return;
  const now = phase(store, d);
  if (now.kind === "drafting" && now.ask) void store.stopAsk(now.ask.id).catch(() => {});
  setCurrent(null);
}

export const editDraft = (text: string) => change({ edited: text });
export const doneDraft = () => setCurrent(null);

/** The words for what applying did: "Replaced the review's message." */
const appliedWords = (how: How, before: string) =>
  !before.trim() ? "Set the review's message." : how === "replace" ? "Replaced the review's message." : "Added to the end of the review's message.";

/** What applying did, with Undo while the message is still what it made. */
export function AppliedLine(props: { store: PageStore; draft: MessageDraft }) {
  const applied = () => props.draft.applied!;
  const same = () => savedMessage(props.store) === applied().after;
  return (
    <div class="md-applied" role="status">
      <span>
        {appliedWords(applied().how, applied().before)} {same() ? "It goes out only when you submit the review." : "You changed it since."}
      </span>
      <Show when={same()}>
        <Button disabled={props.draft.busy} onClick={() => void undoDraft(props.store)}>
          Undo
        </Button>
      </Show>
      <Button onClick={doneDraft}>Done</Button>
    </div>
  );
}

/** The draft's progress while the agent writes it, with Cancel. */
export function DraftingLine(props: { store: PageStore; ask: Ask | null }) {
  return (
    <div class="md-drafting">
      <StatusLine label="Drafting a review message from the answer…" since={props.ask?.started_at} slowAfter={SLOW_MS}>
        <Button onClick={() => cancelDraft(props.store)}>Cancel</Button>
      </StatusLine>
    </div>
  );
}

/** Why drafting failed, over the answer as written, which stands in as the draft. */
export function FailedLine(props: { store: PageStore; failed: string; draft: MessageDraft }) {
  return (
    <p class="md-failed" role="alert">
      <strong>Couldn't draft a message:</strong> {props.failed} The answer as written is below; edit it before you use it.{" "}
      <button type="button" class="md-link" onClick={() => startDraft(props.store, props.draft.source, props.draft.passage, props.draft.how)}>
        Try again
      </button>
    </p>
  );
}

/** The buttons that apply the draft: Replace and Append, or Use as message when there is none. */
function ApplyButtons(props: { store: PageStore; draft: MessageDraft; first?: How | null }) {
  const has = () => savedMessage(props.store).trim() !== "";
  const off = () => props.draft.busy || !proposal(props.store, props.draft).trim() || props.store.locked();
  const order = (): How[] => (props.first === "append" ? ["append", "replace"] : ["replace", "append"]);
  return (
    <Show
      when={has()}
      fallback={
        // Append, so a note the same click saved from the message box stays above the draft.
        <Button disabled={off()} onClick={() => void applyDraft(props.store, "append")}>
          Use as review message
        </Button>
      }
    >
      <For each={order()}>
        {(how) => (
          <Button disabled={off()} onClick={() => void applyDraft(props.store, how)}>
            {how === "replace" ? "Replace message" : "Append to message"}
          </Button>
        )}
      </For>
    </Show>
  );
}

/** The editable draft. */
function DraftBox(props: { store: PageStore; draft: MessageDraft; label?: string; rows?: number }) {
  return (
    <Textarea
      class="md-text"
      label={props.label ?? "Draft review message"}
      rows={props.rows ?? 6}
      grow
      value={proposal(props.store, props.draft)}
      onInput={(e) => editDraft(e.currentTarget.value)}
    />
  );
}

/** The message now, folded to its first line with how many more, so the user sees what Replace drops. */
function NowLine(props: { store: PageStore }) {
  const lines = () => savedMessage(props.store).trim().split("\n").filter(Boolean);
  return (
    <Show when={lines().length > 0} fallback={<p class="md-now w-hint">The review has no message yet.</p>}>
      <p class="md-now w-hint">
        Message now: <q>{lines()[0]}</q>
        {lines().length > 1 ? ` and ${lines().length - 1} more ${lines().length === 2 ? "line" : "lines"}` : ""}
      </p>
    </Show>
  );
}

/** A draft's states as the card, the bar, and the dialog's inline line share: drafting, ready
 * (`ready`), applied, or nothing once stopped. */
function DraftSwitch(props: {
  store: PageStore;
  draft: MessageDraft;
  ready: (now: Extract<Phase, { kind: "ready" }>) => JSX.Element;
  /** In the Ask panel, where the follow-up's own item shows its progress and Stop once saved. */
  inPanel?: boolean;
}) {
  const now = () => phase(props.store, props.draft);
  return (
    <Show when={!props.draft.applied} fallback={<AppliedLine store={props.store} draft={props.draft} />}>
      <Show when={now().kind === "drafting" ? (now() as Extract<Phase, { kind: "drafting" }>) : null}>
        {(drafting) => (
          <Show when={!props.inPanel || !drafting().ask}>
            <DraftingLine store={props.store} ask={drafting().ask} />
          </Show>
        )}
      </Show>
      <Show when={now().kind === "ready" ? (now() as Extract<Phase, { kind: "ready" }>) : null}>{(ready) => props.ready(ready())}</Show>
    </Show>
  );
}

/** Variant A: the preview card under the answer, in the Ask panel. */
export function DraftCard(props: { store: PageStore; draft: MessageDraft }) {
  return (
    <section class="md-card" aria-label="Draft review message" hidden={phase(props.store, props.draft).kind === "drafting" && !!draftAsk(props.store, props.draft) ? true : undefined}>
      <DraftSwitch
        inPanel
        store={props.store}
        draft={props.draft}
        ready={(ready) => (
          <>
            <Show when={ready.failed}>{(why) => <FailedLine store={props.store} failed={why()} draft={props.draft} />}</Show>
            <DraftBox store={props.store} draft={props.draft} />
            <NowLine store={props.store} />
            <div class="md-actions">
              <ApplyButtons store={props.store} draft={props.draft} />
              <Button onClick={() => cancelDraft(props.store)}>Cancel</Button>
            </div>
          </>
        )}
      />
      <Show when={props.draft.error}>{(text) => <p class="w-error" role="alert">{text()}</p>}</Show>
    </section>
  );
}

/** Variant C, in the Ask panel: the draft's progress, then Compare and apply, which opens the dialog. */
export function DraftCompareLine(props: { store: PageStore; draft: MessageDraft }) {
  const [open, setOpen] = createSignal(false);
  return (
    <section class="md-line" aria-label="Draft review message" hidden={phase(props.store, props.draft).kind === "drafting" && !!draftAsk(props.store, props.draft) ? true : undefined}>
      <DraftSwitch
        inPanel
        store={props.store}
        draft={props.draft}
        ready={(ready) => (
          <div class="md-actions">
            <span class="md-ready">{ready.failed ? "Couldn't draft a message; the answer as written is ready to edit." : "Draft ready."}</span>
            <Button onClick={() => setOpen(true)}>Compare and apply</Button>
            <Button onClick={() => cancelDraft(props.store)}>Cancel</Button>
          </div>
        )}
      />
      <Show when={open() && !props.draft.applied && phase(props.store, props.draft).kind === "ready"}>
        <CompareDialog store={props.store} draft={props.draft} onClose={() => setOpen(false)} />
      </Show>
    </section>
  );
}

/** The lines of a message, each with its sign: kept, removed (−), or added (+). */
function Lines(props: { lines: { text: string; sign: " " | "+" | "−" }[]; empty: string }) {
  return (
    <Show when={props.lines.length > 0} fallback={<p class="w-hint">{props.empty}</p>}>
      <ol class="md-lines">
        <For each={props.lines.map((line, i) => ({ ...line, first: line.sign !== " " && props.lines[i - 1]?.sign !== line.sign }))}>
          {(line) => (
            <li class="md-row" data-sign={line.sign === "+" ? "added" : line.sign === "−" ? "removed" : "kept"}>
              <span class="md-sign" aria-hidden="true">
                {line.sign}
              </span>
              <span class="md-row-text">{line.text || " "}</span>
              <Show when={line.first}>
                <span class="md-row-word">{line.sign === "+" ? "added" : "removed"}</span>
              </Show>
            </li>
          )}
        </For>
      </ol>
    </Show>
  );
}

const splitLines = (text: string) => (text.trim() ? text.trim().split("\n") : []);

/** Variant C: the message now beside the message after, Replace or Append, and Edit. */
function CompareDialog(props: { store: PageStore; draft: MessageDraft; onClose(): void }) {
  let dialog: HTMLDialogElement | undefined;
  const has = () => savedMessage(props.store).trim() !== "";
  const [how, setHow] = createSignal<How>(has() ? "append" : "replace");
  const [editing, setEditing] = createSignal(false);
  const now = () => splitLines(savedMessage(props.store));
  const text = () => proposal(props.store, props.draft);
  const before = () => now().map((line) => ({ text: line, sign: how() === "replace" ? ("−" as const) : (" " as const) }));
  const after = () => [
    ...(how() === "append" ? now().map((line) => ({ text: line, sign: " " as const })) : []),
    ...(how() === "append" && now().length ? [{ text: "", sign: "+" as const }] : []),
    ...splitLines(text()).map((line) => ({ text: line, sign: "+" as const })),
  ];
  onSettled(() => {
    // jsdom has no showModal; the open attribute shows the dialog there, without the backdrop.
    if (dialog && !dialog.open) typeof dialog.showModal === "function" ? dialog.showModal() : dialog.setAttribute("open", "");
  });
  const failed = () => {
    const p = phase(props.store, props.draft);
    return p.kind === "ready" ? p.failed : null;
  };
  return (
    <dialog
      class="md-dialog"
      role="dialog"
      aria-label="Compare the review message"
      ref={(element: HTMLDialogElement) => (dialog = element)}
      onCancel={(event) => {
        event.preventDefault();
        dialog?.close?.();
        props.onClose();
      }}
    >
      <header class="md-dialog-head">
        <h2>Review message: now and after</h2>
        <Show when={has()} fallback={<span class="w-hint">The review has no message yet, so the draft becomes it.</span>}>
          <span class="md-how" role="radiogroup" aria-label="How the draft changes the message">
            <label>
              <input type="radio" name="md-how" checked={how() === "append"} onChange={() => setHow("append")} /> Append
            </label>
            <label>
              <input type="radio" name="md-how" checked={how() === "replace"} onChange={() => setHow("replace")} /> Replace
            </label>
          </span>
        </Show>
      </header>
      <Show when={failed()}>{(why) => <FailedLine store={props.store} failed={why()} draft={props.draft} />}</Show>
      <div class="md-columns">
        <section aria-label="Message now">
          <h3>Now</h3>
          <Lines lines={before()} empty="No message." />
        </section>
        <section aria-label="Message after">
          <h3>
            After
            <button type="button" class="md-link" aria-pressed={editing() ? "true" : "false"} onClick={() => setEditing(!editing())}>
              {editing() ? "Done editing" : "Edit draft"}
            </button>
          </h3>
          <Show when={editing()} fallback={<Lines lines={after()} empty="No message." />}>
            <Show when={how() === "append" && now().length > 0}>
              <p class="w-hint">Your message stays above the draft.</p>
            </Show>
            <DraftBox store={props.store} draft={props.draft} rows={10} />
          </Show>
        </section>
      </div>
      <Show when={props.draft.error}>{(t) => <p class="w-error" role="alert">{t()}</p>}</Show>
      <footer class="md-actions md-dialog-foot">
        <Button
          variant="primary"
          disabled={props.draft.busy || !text().trim() || props.store.locked()}
          onClick={async () => {
            await applyDraft(props.store, has() ? how() : "append");
            if (draftOf(props.store)?.applied) {
              dialog?.close?.();
              props.onClose();
            }
          }}
        >
          {!has() ? "Use as review message" : how() === "replace" ? "Replace message" : "Append to message"}
        </Button>
        <Button
          onClick={() => {
            dialog?.close?.();
            props.onClose();
          }}
        >
          Close
        </Button>
      </footer>
    </dialog>
  );
}

/** Variant B, in the Ask panel: a one-line note of where the draft went. */
export function DraftBarNote(props: { store: PageStore; draft: MessageDraft }) {
  return (
    <p class="md-note w-hint" role="status">
      {props.draft.applied ? "Applied under the review's message box." : "The draft shows under the review's message box."}
    </p>
  );
}

/** Variant B: the targets on the review's message box while an answer is carried to it, then the
 * preview under the box. `onCarry` opens a folded decision bar. */
export function MessageDrop(props: { store: PageStore; onCarry?(): void }) {
  const carried = () => {
    const c = carrying();
    return c && c.store === props.store && c.run === props.store.state.review?.run_id ? c : null;
  };
  const [over, setOver] = createSignal<How | null>(null);
  let zones: HTMLDivElement | undefined;
  createEffect(carried, (c) => {
    if (!c) return;
    props.onCarry?.();
    if (c.byKey) requestAnimationFrame(() => zones?.querySelector("button")?.focus());
  });
  const has = () => savedMessage(props.store).trim() !== "";
  const drop = (how: How) => {
    const c = untrack(carried);
    setOver(null);
    setCarrying(null);
    if (c) startDraft(props.store, c.source, c.passage, how);
  };
  const zone = (how: How, label: string, hint: string) => (
    <button
      type="button"
      class="md-zone"
      data-over={over() === how ? "" : undefined}
      onClick={() => drop(how)}
      onDragEnter={(e) => (e.preventDefault(), setOver(how))}
      onDragOver={(e) => {
        e.preventDefault();
        if (e.dataTransfer) e.dataTransfer.dropEffect = "copy";
      }}
      onDragLeave={() => setOver((o) => (o === how ? null : o))}
      onDrop={(e) => {
        e.preventDefault();
        drop(how);
      }}
    >
      <strong>{label}</strong>
      <span>{hint}</span>
    </button>
  );
  const d = () => draftOf(props.store);
  return (
    <>
      <Show when={carried()}>
        {(c) => (
          <div
            class="md-zones"
            role="group"
            aria-label="Put the draft in the review's message"
            ref={(element: HTMLDivElement) => (zones = element)}
            onKeyDown={(e) => {
              if (e.key !== "Escape") return;
              e.stopPropagation();
              setCarrying(null);
            }}
          >
            <span class="md-zones-what">{c().passage ? "Drafting from the selected passage:" : "Drafting from the answer:"}</span>
            <Show when={has()} fallback={zone("replace", "Use as message", "The review has no message yet")}>
              {zone("replace", "Replace message", "Drop to draft a new message in its place")}
              {zone("append", "Append to message", "Drop to draft text after your message")}
            </Show>
            <Button onClick={() => setCarrying(null)}>
              Cancel <kbd aria-hidden="true">Esc</kbd>
            </Button>
          </div>
        )}
      </Show>
      <Show when={!carried() && d()}>
        {(draft) => (
          <section class="md-bar" aria-label="Draft review message">
            <DraftSwitch
              store={props.store}
              draft={draft()}
              ready={(ready) => (
                <>
                  <Show when={ready.failed}>{(why) => <FailedLine store={props.store} failed={why()} draft={draft()} />}</Show>
                  <p class="md-now w-hint">Draft from the Ask answer. Nothing changes until you pick one below.</p>
                  <DraftBox store={props.store} draft={draft()} rows={4} />
                  <div class="md-actions">
                    <ApplyButtons store={props.store} draft={draft()} first={draft().how} />
                    <Button onClick={() => cancelDraft(props.store)}>Cancel</Button>
                  </div>
                </>
              )}
            />
            <Show when={draft().error}>{(t) => <p class="w-error" role="alert">{t()}</p>}</Show>
          </section>
        )}
      </Show>
    </>
  );
}

/** Variant B's grip on an answer: drag it to the message box, or press it to carry the answer there by
 * click or keyboard. */
export function MoveToMessage(props: { store: PageStore; ask: Ask }) {
  const carry = (byKey: boolean, passage: string | null = null) =>
    setCarrying({ store: props.store, run: props.store.state.review!.run_id, source: props.ask, passage, byKey });
  return (
    <button
      type="button"
      class="md-grip"
      draggable="true"
      onClick={(e) => carry(e.detail === 0)}
      onDragStart={(e) => {
        e.dataTransfer?.setData("text/plain", props.ask.answer ?? "");
        if (e.dataTransfer) e.dataTransfer.effectAllowed = "copy";
        carry(false);
      }}
      onDragEnd={() => requestAnimationFrame(() => setCarrying(null))}
    >
      <span class="md-grip-dots" aria-hidden="true">
        ⋮⋮
      </span>
      Drag to message, or click
    </button>
  );
}

/** Variant B: a passage selected in the answer and dragged carries the passage. */
export function carryPassage(store: PageStore, ask: Ask, event: DragEvent) {
  const text = document.getSelection()?.toString().trim() ?? "";
  if (!text || (event.target as HTMLElement | null)?.closest?.(".md-grip")) return;
  setCarrying({ store, run: store.state.review!.run_id, source: ask, passage: text, byKey: false });
}
export const endCarry = () => requestAnimationFrame(() => setCarrying(null));

/** The action on an answer that drafts a message from it: Draft review message, or for a draft, Use
 * as review message. */
export function DraftButton(props: { store: PageStore; ask: Ask }) {
  return (
    <Button disabled={props.store.locked()} onClick={() => startDraft(props.store, props.ask)}>
      {isDraftAsk(props.ask) ? "Use as review message" : "Draft review message"}
    </Button>
  );
}

/** Where the open draft shows in the Ask panel: under the follow-up that drafts it once saved, else
 * under its answer. */
export function draftHost(store: PageStore): number | null {
  const d = draftOf(store);
  if (!d) return null;
  return draftAsk(store, d)?.id ?? d.source.id;
}
