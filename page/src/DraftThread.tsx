import { createMemo, createSignal, createUniqueId, Show } from "solid-js";
import { Button, Markdown, createFeedback, FeedbackLine, type FeedbackResult } from "solid-ditto";
import type { Carried } from "./protocol";
import { addedComment, draftFindings, droppedComment, whyLeftOut, type PageStore } from "./store";
import { ChangedTag, changedSince } from "./SinceImpact";
import { commentLabel, kindLabel, TITLE } from "./text";
import { disputeText, foundByText, sessionEntry } from "./sessions";
import { FixUnder } from "./review/Fixes";

/** The event a draft card opens its editor on, which the Comment box sends to a card on its line. */
export const EDIT_DRAFT = "wooper-edit-draft";

/** A left-out-by-Wooper comment longer than this many lines of text shows its first few, with Show all. */
const LONG_LINES = 12;

/** What the review found of a carried draft, as its meta says it after "from your previous review". */
const CARRIED_STATUS: Record<Carried["status"], string> = {
  still_applies: "still applies",
  check_nearby: "check nearby",
  fixed: "fixed",
  doesnt_hold: "doesn't hold",
  unchecked: "not checked",
  line_gone: "line gone",
};

/**
 * One draft comment, Wooper's finding, a candidate the review left out, or one added, the user's own
 * ("You") or an Ask answer ("From Ask"), wherever the review draws it: under its line in the walkthrough's code and in the Diff, or in
 * a card for a line the diff doesn't show. Its buttons, in its header beside the meta, are Leave out,
 * which folds it to one line with Include to bring it back; Edit, whose editor opens under
 * the meta and saves on ⌘↵ and cancels on Esc; and Discard, for added ones, which deletes it from the drafts (wooper draft remove), so the card goes and the Submit and decision bars say "Discarded.". A
 * candidate the review left out starts left out, says "left out by Wooper" where the user's own
 * leaving out says "left out", and has Discard too. Until the user includes or leaves it out, it doesn't
 * fold: it shows its whole title, a quiet "Left out by Wooper: <reason>" line, and its comment as it
 * would post, so the user can read what the review left out without opening it. A comment longer than
 * 12 lines shows about its first 3, with Show all. Included, it is a draft like a finding, labeled by
 * its text. Each
 * change goes to the host as a wooper-draft request, the card's line says "Leaving out…" or
 * "Discarding…" until the host answers and then what it did or "Failed:" and why, and the drafts the
 * host answers with are what every card and the Submit count show. While the review takes no more
 * changes, the buttons that change it are disabled and the card says why. The editor keeps its text
 * for as long as the card lives, which the diff keeps across its rebuilds; when the comment's text
 * changes elsewhere meanwhile, the editor says "Changed elsewhere" with Reload, which takes the new
 * text. To ask about the comment, the user selects its text, which the Ask panel quotes with the
 * comment's line (selection.ts). A draft carried in from the PR's previous review is the user's, and
 * its meta says "from your previous review" and what the review found of it, such as "still applies"
 * or "not checked"; when the review said to check it, or Wooper moved it by line, a quiet line under
 * the meta says so, and one Wooper started left out, as fixed, not holding, or with its line gone,
 * shows whole with "Left out by Wooper:" and why, as a left-out candidate does. Every
 * left-out card, by the user or by Wooper, takes a lighter background than an included one beside its
 * "left out" word (app.css), so the drafts that won't post read apart from those that will.
 * In a review with several sessions of its agent, the meta says which found it ("found by both",
 * "found by 1 of 2"), and "disputed" when another session left it out at its place; an included
 * disputed comment says under the meta why that session left it out and what the check found.
 * Under a comment the fix agent handled (wooper fixes), FixUnder says what it did, and for a fix its
 * diff and Include fix box.
 * The card opens its editor on EDIT_DRAFT, as the Comment box's "Edit it
 * instead" sends it, and the box focuses a card it added through its data-draft-id and its Edit button's data-draft-edit.
 */
export function DraftThread(props: {
  store: PageStore;
  findingId: string;
  /** Whether the card is the walkthrough's copy in Places to look, under the place's code rather than
   * its line, which its layer shows too: its label names the comment's whole path and line, and
   * Places to look, so the two copies' labels differ. */
  inPlaces?: boolean;
}) {
  const store = props.store;
  const finding = createMemo(() => {
    const review = store.state.review;
    return review ? draftFindings(review).find((f) => f.id === props.findingId) : undefined;
  });
  const choice = () => store.state.review?.drafts.findings[props.findingId];
  const locked = () => store.locked();
  const lockedWhy = () =>
    store.isLocal()
      ? "Your agent reviewed this local work and acts on it, so the page only shows it."
      : store.earlier()
        ? "A newer review replaced this one, so its drafts no longer change."
        : "The review was submitted, so its drafts no longer change.";
  const lockedId = createUniqueId();
  const feedback = createFeedback();
  // While the host has not answered, the card shows the user's Include or Leave out.
  const [pendingInclude, setPendingInclude] = createSignal<boolean | null>(null);
  const included = () => pendingInclude() ?? choice()?.included ?? false;
  // A string, so a new read that brings the same text draws nothing again.
  const text = createMemo(() => choice()?.text ?? finding()?.draft ?? "");
  const [editing, setEditing] = createSignal(false);
  const [edited, setEdited] = createSignal("");
  // The text the editor started from. The editor keeps what the user typed until they save or cancel;
  // when the comment's text changes elsewhere meanwhile, as from a terminal, it says so and offers it.
  const [base, setBase] = createSignal("");
  const busy = () => feedback.pending();
  const changedElsewhere = () => editing() && !busy() && text() !== base();
  const changeOff = () => busy() || locked();
  let editButton: HTMLButtonElement | undefined;

  /** Runs one change on the card's feedback line; resolves false when it failed or another ran. */
  async function change(pending: string, work: () => Promise<FeedbackResult>) {
    let ok = false;
    await feedback.run(pending, async () => {
      const said = await work();
      ok = true;
      return said;
    });
    return ok;
  }

  async function include(next: boolean) {
    if (feedback.busy()) return;
    setPendingInclude(next);
    await change(next ? "Including…" : "Leaving out…", async () => {
      await store.changeDraft({ op: next ? "include" : "leave-out", finding: props.findingId });
      return { text: next ? "Included." : "Left out." };
    });
    setPendingInclude(null);
  }

  function edit() {
    reload();
    setEditing(true);
    feedback.clear();
  }

  /** Starts the editor over from the comment's text as it is now. */
  function reload() {
    setBase(text());
    setEdited(text());
  }

  function stopEditing() {
    setEditing(false);
    requestAnimationFrame(() => editButton?.focus());
  }

  async function save() {
    if (feedback.busy()) return;
    // The saved text comes back as the comment's text, which is no change from elsewhere.
    const before = base();
    setBase(edited());
    const saved = await change("Saving…", async () => {
      await store.changeDraft({ op: "text", finding: props.findingId, text: edited() });
      return { text: "Saved." };
    });
    if (saved) stopEditing();
    else setBase(before);
  }

  async function discard() {
    if (feedback.busy()) return;
    // On success the drafts no longer hold the comment, so the card goes and the bars say so.
    await change("Discarding…", async () => ({ text: await store.discard(props.findingId) }));
  }

  // The candidate the review left out, when the card is one, with why it left it out.
  const dropped = createMemo(() => {
    const review = store.state.review;
    return review ? droppedComment(review, props.findingId) : undefined;
  });
  // The draft carried in from the PR's previous review, when the card is one.
  const carried = () => {
    const review = store.state.review;
    return review ? addedComment(review, props.findingId)?.carried : undefined;
  };
  // Why Wooper started it left out, until the user includes or leaves it out.
  const why = createMemo(() => {
    const review = store.state.review;
    return review ? whyLeftOut(review, props.findingId) : undefined;
  });
  /** Whether the comment goes out, and why one is left out that the user didn't leave out: the review
   * left it out or said a carried draft is fixed, a carried draft's line is gone, or GitHub takes no
   * comment on its line, so Wooper starts it left out (submit::read_drafts). The user's own choice is
   * "left out" and the drafts then name it. */
  const inclusion = () => {
    if (included()) return "included";
    if (why() !== undefined) return `left out by ${TITLE}`;
    if (finding()?.in_diff === false) return "left out: line isn't in the PR's diff";
    return "left out";
  };
  // A candidate on no line of the diff has line 0 and names only its file.
  const lineOf = (path: string | undefined) => `${path}${finding()?.line ? `:${finding()?.line}` : ""}`;
  const place = () => lineOf(finding()?.path.split("/").pop());
  const regionLabel = () => (props.inPlaces ? `Draft comment on ${lineOf(finding()?.path)} in Places to look` : `Draft comment on ${place()}`);
  const describedBy = () => (locked() ? lockedId : undefined);
  // Whether the card is a candidate the review left out that the user hasn't included or left out:
  // it shows whole, not folded to one line, since the user hasn't read it yet.
  const leftOutByWooper = () => !included() && !editing() && why() !== undefined;
  const folded = () => !included() && !editing() && !leftOutByWooper();
  const bodyId = createUniqueId();
  const long = () => text().split("\n").length > LONG_LINES;
  const [all, setAll] = createSignal(false);

  return (
    <Show when={finding()}>
      {(f) => {
        const own = () => f().kind === "comment";
        // Who wrote it: Wooper, the user, or Wooper's agent in an Ask answer or a place's suggested
        // comment the user added.
        const added = () => addedComment(store.state.review!, props.findingId);
        const who = () => {
          const origin = added()?.origin;
          return origin === "ask" ? "From Ask" : origin === "place" ? `Suggested by ${TITLE}` : "You";
        };
        // A comment carried from a finding of the previous review is Wooper's, labeled as it posts.
        const fromFinding = () => added()?.origin === "finding";
        const label = () =>
          f().kind === "dropped" || fromFinding() ? (commentLabel(text()) ?? kindLabel(added()?.kind ?? "other")) : kindLabel(f().kind);
        // For a review with several sessions: which found it, and whether one left it out.
        const sessions = () => store.state.review?.sessions;
        const entry = () => sessionEntry(sessions(), props.findingId);
        const found = () => {
          const record = sessions();
          const e = entry();
          return record && e ? ` · ${foundByText(record, e)}${e.disputed ? " · disputed" : ""}` : "";
        };
        // A disputed comment still included says both sides; one the check found doesn't hold says it
        // in why it was left out.
        const dispute = () => (store.state.review?.sessions?.findings[props.findingId] ? disputeText(entry()!) : null);
        const meta = () =>
          (own() && !fromFinding() ? `${who()} · draft comment` : `${TITLE}'s draft comment · ${label()}`) + found() + (carried() ? ` · from your previous review, ${CARRIED_STATUS[carried()!.status]}` : "");
        return (
          <section
            class={folded() ? "w-thread w-thread-folded" : leftOutByWooper() ? "w-thread w-thread-left-out" : "w-thread"}
            aria-label={regionLabel()}
            tabindex="-1"
            ref={(element: HTMLElement) => element.addEventListener(EDIT_DRAFT, () => !editing() && edit())}
            data-draft-id={props.findingId}
            data-included={included() ? "yes" : "no"}
            data-draft-path={f().path}
            data-draft-side={f().side}
            data-draft-line={f().line}
          >
            <div class="w-thread-head">
              <p class="w-thread-meta">
                {meta()} · {place()} · {inclusion()}
                <Show when={changedSince(store.state.review, "drafts", props.findingId)}>
                  {" "}
                  <ChangedTag />
                </Show>
              </p>
              <Show when={folded()}>
                <span class="w-thread-summary">{own() ? text() : f().title}</span>
              </Show>
              {/* Leave out, Edit, and Discard in that order; one button for Leave out and Include, so the
                  focus stays on it as the card folds and unfolds. */}
              <Show when={!editing()}>
                <div class="w-thread-buttons">
                  <Button disabled={changeOff()} aria-describedby={describedBy()} onClick={() => include(!included())}>
                    {included() ? "Leave out" : "Include"}
                  </Button>
                  <Show when={included()}>
                    <Button
                      ref={(element: HTMLButtonElement) => (editButton = element)}
                      data-draft-edit
                      disabled={changeOff()}
                      aria-describedby={describedBy()}
                      onClick={edit}
                    >
                      Edit
                    </Button>
                  </Show>
                  <Show when={own() || dropped()}>
                    <Button disabled={changeOff()} aria-describedby={describedBy()} onClick={discard}>
                      Discard
                    </Button>
                  </Show>
                </div>
              </Show>
            </div>
            <Show when={leftOutByWooper()}>
              <p class="w-thread-title">{f().title}</p>
            </Show>
            <Show when={why()}>
              {(reason) => (
                <p class="w-hint w-thread-why">
                  Left out by {TITLE}: {reason()}
                </p>
              )}
            </Show>
            <Show when={dispute()}>
              {(text) => <p class="w-hint w-thread-dispute">Disputed: {text()}</p>}
            </Show>
            <Show when={carried()?.note}>
              {(note) => <p class="w-hint w-thread-note">{note()}</p>}
            </Show>
            {/* The comment as it would post; a long one cut to about 3 lines, which the find bar opens
                through its Show all, as it opens the PR's description. */}
            <Show when={leftOutByWooper()}>
              <div class="w-thread-body" id={bodyId} data-clip={long() && !all() ? "" : undefined}>
                <Markdown content={text()} />
              </div>
              <Show when={long()}>
                <button type="button" class="w-link w-thread-more" aria-expanded={all() ? "true" : "false"} aria-controls={bodyId} onClick={() => setAll(!all())}>
                  {all() ? "Show less" : "Show all"}
                </button>
              </Show>
            </Show>
            <Show when={editing()}>
              <textarea
                class="w-textarea"
                aria-label="Comment"
                rows={Math.min(12, Math.max(4, edited().split("\n").length + 1))}
                value={edited()}
                ref={(element: HTMLTextAreaElement) => requestAnimationFrame(() => element.focus())}
                onInput={(e) => setEdited(e.currentTarget.value)}
                onKeyDown={(event) => {
                  if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) {
                    event.preventDefault();
                    void save();
                  } else if (event.key === "Escape" && !busy()) {
                    // Ahead of the walkthrough's Esc, which would close the open place.
                    event.preventDefault();
                    event.stopPropagation();
                    stopEditing();
                  }
                }}
              />
            </Show>
            <Show when={included() && !editing()}>
              <div class="w-thread-body">
                <Markdown content={text()} />
              </div>
            </Show>
            {/* The comment's fix (wooper fixes), with its diff and Include fix box. */}
            <Show when={!folded() && !editing()}>
              <FixUnder store={store} findingId={props.findingId} />
            </Show>
            <Show when={changedElsewhere()}>
              <p class="w-hint" role="status">
                Changed elsewhere ·{" "}
                <button type="button" class="w-link" onClick={reload}>
                  Reload
                </button>
              </p>
            </Show>
            <Show when={editing() || locked()}>
              <div class="w-thread-actions">
                <Show when={editing()}>
                  <Button variant="primary" disabled={busy()} onClick={save}>
                    {busy() ? "Saving…" : "Save"}
                  </Button>
                  <Button disabled={busy()} onClick={stopEditing}>
                    Cancel
                  </Button>
                  <span class="w-hint">⌘↵ saves · Esc cancels</span>
                </Show>
                <Show when={locked()}>
                  <span id={lockedId} class="w-hint">
                    {lockedWhy()}
                  </span>
                </Show>
              </div>
            </Show>
            <FeedbackLine line={feedback.line()} held />
          </section>
        );
      }}
    </Show>
  );
}
