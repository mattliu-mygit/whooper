import { createMemo, createSignal, For, Show } from "solid-js";
import { Button, Diff, parsePatchFiles } from "solid-ditto";
import { createFeedback, LineView, message } from "../feedback";
import { fixIncluded, type Fix, type FixJob } from "../protocol";
import { wantedFixes, type PageStore } from "../store";

/** How the line under a comment names a fix's status. */
const STATUS: Record<Fix["status"], string> = { fixed: "Fix", declined: "No fix", doesnt_hold: "Doesn't hold" };

/** What the newest fix job says: that it runs, what it made, or why it failed. */
function jobText(job: FixJob, fixes: Fix[]): string {
  if (job.status === "fixing" && job.approvals?.length) return "The fix agent waits on your approval, at the top of the review.";
  // The panel lists the conversation as "Fixes" (OWN_AGENTS in Ask.tsx), not by its number.
  if (job.status === "fixing") return "Fixing the included comments… Follow it as Fixes in the Ask panel.";
  if (job.status === "failed") return `The fix agent failed: ${job.problem ?? "it stopped."}`;
  const counts = Object.entries({ fixed: "fixed", declined: "declined", doesnt_hold: "don't hold" })
    .map(([status, word]) => [fixes.filter((f) => f.status === status).length, word] as const)
    .filter(([count]) => count > 0)
    .map(([count, word]) => `${count} ${word}`);
  return `Fixes: ${counts.join(" · ") || "none made"}`;
}

/**
 * Generate fixes, in the decision bars: starts whooper fixes, an agent that fixes the included
 * comments with no fix yet, one commit per comment; while it runs, that it does; then what it made, or
 * why it failed, with Generate fixes again. Its conversation is in the Ask panel as "Swarm · Fixes",
 * where a follow-up changes a fix. A review that takes no more changes, or has no included comment
 * that isn't a question or a request for evidence and has no current fix (wantedFixes), offers no
 * start.
 */
export function FixesLine(props: { store: PageStore }) {
  const feedback = createFeedback();
  const fixes = () => props.store.state.review?.fixes ?? { jobs: [], comments: {} };
  const last = () => fixes().jobs[fixes().jobs.length - 1] ?? null;
  const start = () =>
    // The job's own line says it runs and where to follow it, so a start that worked says nothing more.
    void feedback.run("Starting a fix agent…", async () => {
      await props.store.startFixes();
      return { text: "" };
    });
  // While the start runs, the status line says so in place of the job's text, as the job's own line
  // will, rather than in a notice box; only a failure to start shows below it.
  const starting = () => {
    const now = feedback.line();
    if (!now || !("pending" in now)) return null;
    return now.slow ? `${now.pending} still working` : now.pending;
  };
  const failed = () => {
    const now = feedback.line();
    return now && !("pending" in now) ? now : null;
  };
  const offered = () => !props.store.locked() && last()?.status !== "fixing" && !!props.store.state.review && wantedFixes(props.store.state.review).length > 0;
  return (
    <Show when={offered() || last()}>
      <div class="w-fixes-line" role="group" aria-label="Fixes">
        <Show when={starting()} fallback={<Show when={last()}>{(job) => <span class="w-hint">{jobText(job(), Object.values(fixes().comments))}</span>}</Show>}>
          {(text) => (
            <span class="w-hint" role="status">
              {text()}
            </span>
          )}
        </Show>
        <Show when={offered()}>
          <Show
            when={last()}
            fallback={
              <Button disabled={feedback.pending()} onClick={start}>
                Generate fixes
              </Button>
            }
          >
            <button type="button" class="w-link" disabled={feedback.pending()} onClick={start}>
              Generate fixes again
            </button>
          </Show>
        </Show>
        <LineView line={failed()} held={false} />
      </div>
    </Show>
  );
}

/**
 * The fix of one comment, under the comment: its status and reason, and when the comment changed
 * since, it needs other fixes, it doesn't apply alone, or a re-review carried it from the PR's earlier
 * review, that too; for a fixed one, an Include fix box
 * (whooper draft include-fix or leave-out-fix) and its diff.
 */
export function FixUnder(props: { store: PageStore; findingId: string }) {
  const fix = () => props.store.state.review?.fixes.comments[props.findingId];
  // Included as the drafts say, which a draft write's reply sets at once, rather than as the fixes
  // were last read, which waits on the page's next read of the review.
  const included = () => {
    const review = props.store.state.review;
    return !!review && fixIncluded(review.fixes.comments, review.drafts.findings, props.findingId);
  };
  // The box's choice while its write runs, and why the last one failed. A worked write says nothing,
  // since the box shows it, so no line comes and goes under it; writing is read at once by a click.
  const [pending, setPending] = createSignal<boolean | null>(null);
  const [failed, setFailed] = createSignal<string | null>(null);
  let writing = false;
  const files = createMemo(() => {
    const patch = fix()?.patch;
    return patch ? parsePatchFiles(patch).flatMap((parsed) => parsed.files) : [];
  });
  async function include(next: boolean) {
    if (writing) return;
    writing = true;
    setPending(next);
    setFailed(null);
    try {
      await props.store.changeDraft({ op: next ? "include-fix" : "leave-out-fix", finding: props.findingId });
    } catch (e) {
      setFailed(message(e));
    }
    writing = false;
    setPending(null);
  }
  const notes = () => {
    const f = fix()!;
    return [
      f.stale && "the comment changed since this fix",
      f.depends_on?.length && `needs the fix for ${f.depends_on.join(", ")}`,
      f.status === "fixed" && f.applies_alone === false && !f.depends_on?.length && "doesn't apply alone on the head",
      f.carried_from && "carried from the earlier review",
    ].filter(Boolean);
  };
  return (
    <Show when={fix()}>
      {(f) => (
        <div class="w-fix" data-fix-status={f().status}>
          <p class="w-hint">
            {STATUS[f().status]}: {f().reason}
            <For each={notes()}>{(note) => <> · {note}</>}</For>
          </p>
          <Show when={f().status === "fixed" && f().patch}>
            <label class="w-fix-include">
              <input
                type="checkbox"
                checked={pending() ?? included()}
                disabled={pending() !== null || props.store.locked()}
                onChange={(event) => void include(event.currentTarget.checked)}
              />{" "}
              Include fix
            </label>
            <For each={files()}>{(file) => <Diff file={file} layout="unified" />}</For>
          </Show>
          <LineView line={failed() === null ? null : { failed: failed()! }} held />
        </div>
      )}
    </Show>
  );
}
