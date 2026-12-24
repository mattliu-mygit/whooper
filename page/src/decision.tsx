import { createSignal, For, Show, untrack } from "solid-js";
import { Button } from "solid-ditto";
import { CallError } from "solid-ditto/plugin-page";
import type { Review } from "./protocol";
import { countedDrafts, draftFindings, includedFixes, leftOutByWhooper, safeToApprove, threadReplies, type PageStore } from "./store";
import { concernWords, isConcern, TITLE } from "./text";

/** whooper-submit's exit code when the review approves a run that is not safe to approve. */
const NOT_SAFE = 11;
/** What lets a submit through that whooper-submit refused with exit 12: posting would notify a person
 * or team that the review @-mentions. */
const MENTIONS = { code: 12, flag: "--allow-mentions", label: "Post anyway" };
const APPROVE_ANYWAY = { flag: "--approve-anyway", label: "Approve anyway" };
/** whooper-submit's flag that pushes the included fixes to the PR's branch before it posts. */
const WITH_FIXES = "--with-fixes";
/** whooper-submit's exit code when an included comment sits on a line outside the PR's diff, where
 * GitHub takes no comment (OUTSIDE_DIFF_EXIT in lib/whooper.py). No flag lets it through: the user
 * leaves those comments out, or makes their point in the review's message. */
const OUTSIDE_DIFF = 14;

/** A submit whooper-submit refused, or would refuse, for a reason the page knows: why, in words, the
 * comments it named, what the page advises after them, the flag and button that let it through, if one
 * does, and whether Post as comment is offered instead. The buttons ask what to do, so no line does. */
interface Refusal {
  why: string;
  named: string[];
  hint?: string;
  override: { flag: string; label: string } | null;
  comment?: boolean;
}

/**
 * Why Whooper judges the open review not safe to approve, as run_concerns in src/submit.rs does: it
 * flagged findings other than nits, the user included a candidate it left out or a comment carried
 * from a finding of the previous review that is no nit, it didn't read the whole change, or its verdict says to look first. A run with one question says
 * "Whooper flagged a question on this PR: Does retry hold the lock?"; one with several names each
 * title on its own line. The user approves anyway or posts the review as a comment. A comment whose
 * fix the submit pushes (fixed) is addressed, as whooper-submit --with-fixes counts it.
 */
function notSafe(review: Review, fixed: string[] = []): Refusal {
  const findings = review.findings;
  const flagged = [...findings.findings, ...countedDrafts(review)].filter((f) => isConcern(f.kind) && !fixed.includes(f.id));
  const sentences = findings.status === "skipped" ? ["Whooper didn't read the whole change."] : [];
  const words = concernWords(flagged.map((f) => f.kind));
  if (flagged.length === 1) sentences.push(`Whooper flagged ${words} on this PR: ${flagged[0].title}`);
  else if (flagged.length > 1) sentences.push(`Whooper flagged ${words} on this PR:`);
  if (sentences.length === 0) sentences.push(`Whooper says to look at this PR before approving: ${findings.approval.reason}`);
  return {
    why: sentences.join(" "),
    named: flagged.length > 1 ? flagged.map((f) => f.title) : [],
    override: APPROVE_ANYWAY,
    comment: true,
  };
}

/** Whether an approval with fixes committed is safe, as whooper-submit --with-fixes judges it
 * (concerns in src/submit.rs): the review read the whole change, each flagged comment has a fix that
 * pushes, and its verdict approves or rests on findings every one of which, but nits, the push fixes. */
function safeWithFixes(review: Review, fixed: string[]): boolean {
  const concerns = [...review.findings.findings, ...countedDrafts(review)].filter((f) => isConcern(f.kind));
  const verdict = review.findings.approval.verdict === "approve_once_ci_passes" || review.findings.findings.some((f) => f.kind !== "nit");
  return review.findings.status !== "skipped" && verdict && concerns.every((f) => fixed.includes(f.id));
}

/** The refusal a submit's error is, or null for any other failure, which shows as an error. Prompting
 * Time's confirmation shows whooper-submit's refusal itself, and once the user closes it, the page
 * shows it again here with the button that lets it through. */
function refusalOf(e: unknown, review: Review, fixed: string[]): Refusal | null {
  if (!(e instanceof CallError)) return null;
  const { exit_code: code, stderr = "" } = e.failure;
  if (code === OUTSIDE_DIFF)
    return {
      why: "Some included comments sit on lines outside this PR's change. Leave them out or make the point in the review's message.",
      // whooper-submit names each on a line of its own: "  finding 2: <title> (<path>:<line>)".
      named: stderr
        .split("\n")
        .map((line) => line.trim())
        .filter((line) => line.startsWith("finding ")),
      override: null,
    };
  // The page asks before an approval of a run that is not safe to approve, so this refusal comes only
  // when the run's drafts changed elsewhere, such as with bin/whooper draft, after the page read them,
  // or with fixes committed. A fix whose finding whooper-submit still names ("  finding 2 is a
  // caller_visible_bug: ...") addresses nothing, as when it won't push to a fork that blocks pushes.
  if (code === NOT_SAFE) return notSafe(review, fixed.filter((id) => !stderr.includes(`finding ${id} is a `)));
  return code === MENTIONS.code ? mentionsRefusal(stderr) : null;
}

/**
 * whooper-submit's refusal of the @-mentions that would notify someone (exit 12), which names each
 * handle and where it is on a line of its own: "  @alice in the comment on a.go:3 (finding 1)". A
 * handle that isn't a person or team, such as the package @example-org/components, notifies no one once
 * it's in backticks, so the page says so and offers Post anyway for the rest.
 */
function mentionsRefusal(stderr: string): Refusal {
  const named = stderr
    .split("\n")
    .filter((line) => line.startsWith("  @"))
    .map((line) => line.trim());
  return {
    why: "Posting would notify these people or teams on GitHub:",
    named,
    hint: "If one isn't a person or team, such as a package name, put it in backticks in its comment, and GitHub won't notify anyone.",
    override: MENTIONS,
  };
}

export type Decision = ReturnType<typeof createDecision>;

/** Why the bars offer no Approve on the user's own PR. */
export const OWN_PR = "GitHub doesn't let you approve your own PR.";

/**
 * The open review's decision, which the diff's submit bar and the walkthrough's decision bar both
 * offer: how many comments go out, Comment or Approve, which whooper-draft saves at once, the review's
 * message, which it saves when the box loses focus, and Submit review, which Prompting Time confirms
 * first. After a refusal the page knows, `refusal` says why, and names the button that sends the
 * review again with the flag that lets it through, if one does. Before Prompting Time's confirmation,
 * whose only way past a refusal is Close, an approval of a run Whooper judges not safe to approve
 * shows `refusal` asking the user to approve anyway or post as a comment. A review goes back to the list
 * once the user confirmed it (store.submit), so only its refusals and failures before then show here,
 * and why posting failed after, when it opens again from there.
 */
export function createDecision(store: PageStore) {
  const drafts = () => store.state.review!.drafts;
  // The draft comments and a follow-up's thread replies that go out.
  const comments = () =>
    [...draftFindings(store.state.review!), ...threadReplies(store.state.review!)].filter((f) => drafts().findings[f.id]?.included).length;
  // A submit of this review that failed after the user confirmed it, which the decision starts from.
  const failed = untrack(() => (store.state.submitFailure?.run_id === store.state.review!.run_id ? store.state.submitFailure : null));
  const [pendingEvent, setPendingEvent] = createSignal<"APPROVE" | "COMMENT" | null>(null);
  // GitHub refuses an approval of the user's own PR, so there the decision is a comment, whatever the
  // drafts say, such as a safe run's drafts, which start as an approval.
  const ownPr = () => !!store.state.shown?.own_pr;
  const event = () => (ownPr() ? "COMMENT" : (pendingEvent() ?? drafts().event));
  // Whether the user chose a choice with fixes committed, which the page keeps, not the drafts; it
  // counts only while a fix is included.
  const [fixesChosen, setFixesChosen] = createSignal(failed?.flags.includes(WITH_FIXES) ?? false);
  const fixed = () => includedFixes(store.state.review!);
  const withFixes = () => fixesChosen() && fixed().length > 0;
  // What the user typed in the message box since the drafts last held it, or null; otherwise the box
  // shows the drafts' message.
  const [typed, setTyped] = createSignal<string | null>(null);
  const message = () => typed() ?? drafts().message;
  // The message save that the box's blur started. The blur comes from the very click that submits, so
  // the save disables no button, which would swallow that click; the submit waits for it instead.
  let saving: Promise<unknown> = Promise.resolve();
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal(failed?.message ?? "");
  // The flags the user added by pressing Approve anyway or Post anyway, which the next of
  // those buttons keeps, and the last submit's refusal.
  const [flags, setFlags] = createSignal<string[]>(failed?.flags.filter((flag) => flag !== WITH_FIXES) ?? []);
  const [refusal, setRefusal] = createSignal<Refusal | null>(null);
  // Whether a comment review would post nothing, which whooper-submit refuses: no comment included
  // and no message.
  const nothing = () => comments() === 0 && !message().trim();

  /** Runs work, shows its error, if any, and resolves with whether it succeeded. A cancelled
   * confirmation is the user's own choice, so it shows nothing. */
  async function attempt(work: () => Promise<unknown>): Promise<boolean> {
    try {
      await work();
      setError("");
      return true;
    } catch (e) {
      setError(e instanceof CallError && e.failure.stage === "cancelled" ? "" : (e as Error).message);
      return false;
    }
  }

  /** attempt, with the decision's buttons disabled while work runs. */
  async function run(work: () => Promise<unknown>): Promise<boolean> {
    setBusy(true);
    try {
      return await attempt(work);
    } finally {
      setBusy(false);
    }
  }

  /** Makes the review an approval or a comment with whooper-draft, with fixes committed or not (as
   * chosen so far, by default), and resolves with whether it did. The last submit's refusal goes,
   * since it was of the other choice. */
  async function choose(next: "APPROVE" | "COMMENT", fixes = fixesChosen()): Promise<boolean> {
    setRefusal(null);
    setFixesChosen(fixes);
    setPendingEvent(next);
    const chosen = await run(() => store.changeDraft({ op: next === "APPROVE" ? "approve" : "comment" }));
    setPendingEvent(null);
    return chosen;
  }

  /**
   * Prompting Time confirms first; a cancelled or refused confirmation comes back as the host's
   * error, with whooper-submit's exit code when it refused. The message the box holds is saved
   * first, so the confirmation shows it. Submit review sends no flags; each override button adds its
   * flag to those the user added before. An approval of a run that is not safe to approve, without
   * --approve-anyway, asks the user first and calls nothing; with fixes committed, the fixed comments
   * count as addressed (safeWithFixes). whooper-submit judges it again, and refuses with exit 11 when
   * the fixes won't push, as to a fork that blocks pushes.
   */
  async function submit(flag?: string) {
    const next = flag ? [...flags(), flag] : [];
    setFlags(next);
    setRefusal(null);
    // Drafts that approve the user's own PR post as the comment the bar shows.
    if (ownPr() && drafts().event === "APPROVE" && !(await choose("COMMENT"))) return;
    const review = store.state.review!;
    const pushed = withFixes() ? fixed() : [];
    const safe = withFixes() ? safeWithFixes(review, pushed) : safeToApprove(store.state.shown, review);
    if (event() === "APPROVE" && !safe && !next.includes(APPROVE_ANYWAY.flag)) {
      setRefusal(notSafe(review, pushed));
      return;
    }
    await run(async () => {
      // The save the box's blur started, then whatever it did not save, such as after it failed.
      await saving;
      await saveTyped();
      try {
        await store.submit(withFixes() ? [WITH_FIXES, ...next] : next);
      } catch (e) {
        // A refusal the page knows shows as the decision's refusal, not as an error.
        const known = refusalOf(e, review, pushed);
        if (!known) throw e;
        setRefusal(known);
      }
    });
  }

  /** Saves what the user typed with whooper-draft, unless the drafts hold it already. */
  async function saveTyped() {
    const text = typed();
    if (text === null) return;
    if (text !== drafts().message) await store.changeDraft({ op: "message", text });
    // What the user typed since the save started stays in the box.
    if (typed() === text) setTyped(null);
  }

  return {
    comments,
    /** How many draft comments go out and how many don't, with those the review left out and the user
     * hasn't touched apart: "2 included · 1 left out · 3 left out by Whooper". */
    counts: () => {
      const review = store.state.review!;
      const byWhooper = leftOutByWhooper(review).length;
      const leftOut = draftFindings(review).length + threadReplies(review).length - comments() - byWhooper;
      return `${comments()} included · ${leftOut} left out${byWhooper > 0 ? ` · ${byWhooper} left out by ${TITLE}` : ""}`;
    },
    event,
    /** Whether the user wrote the PR, so the bars offer Comment and no Approve. */
    ownPr,
    /** Whether the review goes with its included fixes committed (whooper-submit --with-fixes). */
    withFixes,
    /** Whether the bars offer Commit N fixes: at least one fix is included. */
    fixable: () => fixed().length > 0,
    /** The checkbox that commits the included fixes: "Commit 2 fixes". */
    fixesLabel: () => `Commit ${fixed().length} fix${fixed().length === 1 ? "" : "es"}`,
    /** Commits the included fixes with the submit, or not; the last submit's refusal goes, as on
     * choose, since it was of the other choice. */
    commitFixes(on: boolean) {
      setRefusal(null);
      setFixesChosen(on);
    },
    message,
    busy,
    error,
    /** What posts when the message stays empty (whooper-submit): an approval with comments says
     * "Pre-approving to unblock". */
    placeholder: () => (event() === "APPROVE" ? (comments() > 0 ? "Pre-approving to unblock" : "No message") : "Message (optional)"),
    /** Whether there is nothing to submit: no comment, no message, and no approval. */
    nothing: () => nothing() && event() === "COMMENT",
    /** Whether Post as comment would post nothing, since the review includes no comment and has no message. */
    nothingToComment: nothing,
    refusal: () => (store.locked() ? null : refusal()),
    /** Whether the refusal offers a button past it (Approve anyway, Post as comment, Post anyway),
     * which then stands in for Submit review. */
    offersWayPast: () => Boolean(!store.locked() && (refusal()?.override || refusal()?.comment)),
    choose,
    /** Shows the box's text as the user types it. */
    typeMessage: (text: string) => setTyped(text),
    /** Saves the box's text, as its blur does. */
    saveMessage() {
      saving = attempt(saveTyped);
    },
    submit,
    /** Makes the review a comment, as the Comment choice does, keeping fixes committed when chosen,
     * then submits it. */
    async postAsComment() {
      if (await choose("COMMENT", withFixes())) await submit();
    },
  };
}

/**
 * whooper-submit's refusal of the last submit, as both bars show it: why, each comment it named, and
 * the button that sends the review again with the flag that lets it through, if one does.
 */
export function SubmitRefusal(props: { store: PageStore; decision: Decision; class?: string }) {
  return (
    <Show when={props.decision.refusal()}>
      {(refusal) => (
        <>
          <div class={`w-hint w-refusal${props.class ? ` ${props.class}` : ""}`}>
            {refusal().why}
            <Show when={refusal().named.length > 0}>
              <ul class="w-refused">
                <For each={refusal().named}>{(name) => <li>{name}</li>}</For>
              </ul>
            </Show>
            <Show when={refusal().hint}>{(hint) => <> {hint()}</>}</Show>
          </div>
          <Show when={refusal().override}>
            {(override) => (
              <Button disabled={props.decision.busy() || props.store.held()} onClick={() => props.decision.submit(override().flag)}>
                {override().label}
              </Button>
            )}
          </Show>
          <Show when={refusal().comment}>
            <Button
              disabled={props.decision.busy() || props.store.held() || props.decision.nothingToComment()}
              onClick={() => props.decision.postAsComment()}
            >
              Post as comment
            </Button>
          </Show>
        </>
      )}
    </Show>
  );
}
