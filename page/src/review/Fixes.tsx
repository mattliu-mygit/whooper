import { createMemo, createSignal, For, Show } from "solid-js";
import { Button, Diff, parsePatchFiles } from "solid-ditto";
import { createFeedback, FeedbackLine } from "../feedback";
import type { Fix, FixJob } from "../protocol";
import type { PageStore } from "../store";
import { plural } from "../text";

/** How the line under a comment names a fix's status. */
const STATUS: Record<Fix["status"], string> = { fixed: "Fix", declined: "No fix", doesnt_hold: "Doesn't hold" };

/** What the newest fix job says: that it runs, what it made, or why it failed. */
function jobText(job: FixJob, fixes: Fix[]): string {
  if (job.status === "fixing" && job.approvals?.length) return "The fix agent waits on your approval, at the top of the review.";
  if (job.status === "fixing") return "An agent is fixing the included comments…";
  if (job.status === "failed") return `The fix agent failed: ${job.problem ?? "it stopped."}`;
  const count = (status: Fix["status"]) => fixes.filter((f) => f.status === status).length;
  return `Fixes: ${count("fixed")} fixed, ${count("declined")} declined, ${count("doesnt_hold")} don't hold. Each shows under its comment.`;
}

/**
 * Generate fixes, in the decision bars: starts whooper fixes, an agent that fixes the included
 * comments with no fix yet, one commit per comment; while it runs, that it does; then what it made, or
 * why it failed, with Generate fixes again. Its conversation is in the Ask panel as "Swarm · Fixes",
 * where a follow-up changes a fix. A review that takes no more changes offers no start.
 */
export function FixesLine(props: { store: PageStore }) {
  const feedback = createFeedback();
  const fixes = () => props.store.state.review?.fixes ?? { jobs: [], comments: {} };
  const last = () => fixes().jobs[fixes().jobs.length - 1] ?? null;
  const start = () =>
    void feedback.run("Starting a fix agent…", async () => {
      const started = await props.store.startFixes();
      // The panel lists the conversation as "Fixes" (OWN_AGENTS in Ask.tsx), not by its number.
      return { text: `Started fixing ${plural(started.comments, "comment")}; follow it as Fixes in the Ask panel.` };
    });
  return (
    <Show when={!props.store.locked() || last()}>
      <div class="w-fixes-line" role="group" aria-label="Fixes">
        <Show when={last()}>{(job) => <span class="w-hint">{jobText(job(), Object.values(fixes().comments))}</span>}</Show>
        <Show when={!props.store.locked() && last()?.status !== "fixing"}>
          <Button disabled={feedback.pending()} onClick={start}>
            {last() ? "Generate fixes again" : "Generate fixes"}
          </Button>
        </Show>
        <FeedbackLine feedback={feedback} held={false} />
      </div>
    </Show>
  );
}

/**
 * The fix of one comment, under the comment: its status and reason, and when the comment changed
 * since, it needs other fixes, or it doesn't apply alone, that too; for a fixed one, an Include fix box
 * (whooper draft include-fix or leave-out-fix) and its diff.
 */
export function FixUnder(props: { store: PageStore; findingId: string }) {
  const fix = () => props.store.state.review?.fixes.comments[props.findingId];
  const feedback = createFeedback();
  const [pending, setPending] = createSignal<boolean | null>(null);
  const files = createMemo(() => {
    const patch = fix()?.patch;
    return patch ? parsePatchFiles(patch).flatMap((parsed) => parsed.files) : [];
  });
  async function include(next: boolean) {
    if (feedback.busy()) return;
    setPending(next);
    await feedback.run(next ? "Including the fix…" : "Leaving the fix out…", async () => {
      await props.store.changeDraft({ op: next ? "include-fix" : "leave-out-fix", finding: props.findingId });
      return { text: next ? "The fix is included; a choice with fixes committed pushes it." : "The fix stays out." };
    });
    setPending(null);
  }
  const notes = () => {
    const f = fix()!;
    return [
      f.stale && "the comment changed since this fix",
      f.depends_on?.length && `needs the fix for ${f.depends_on.join(", ")}`,
      f.status === "fixed" && f.applies_alone === false && !f.depends_on?.length && "doesn't apply alone on the head",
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
                checked={pending() ?? f().included}
                disabled={feedback.pending() || props.store.locked()}
                onChange={(event) => void include(event.currentTarget.checked)}
              />{" "}
              Include fix
            </label>
            <For each={files()}>{(file) => <Diff file={file} layout="unified" />}</For>
          </Show>
          <FeedbackLine feedback={feedback} held />
        </div>
      )}
    </Show>
  );
}
