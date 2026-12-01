import { For, Show } from "solid-js";
import type { FollowUp, FollowUpStatus, Overview } from "../protocol";
import type { PageStore } from "../store";
import { Inline } from "../text";

/** How Your comments names what became of a comment, and of one the follow-up said nothing of. */
const STATUS: Record<FollowUpStatus | "unchecked", string> = { fixed: "Fixed", answered: "Answered", open: "Still open", unchecked: "Not checked" };

/** One comment the user posted, with what the follow-up says became of it. */
export type YourComment = {
  id: string;
  status: FollowUpStatus | "unchecked";
  summary: string;
  evidence: string | null;
  at: string | null;
  url: string | null;
};

/**
 * The comments a follow-up checks, in the order the user posted them, each with what the overview's
 * follow_up says became of it; one it says nothing of is not checked. Empty for a review that is no
 * follow-up.
 */
export function yourComments(followUp: FollowUp | null | undefined, overview: Overview | null | undefined): YourComment[] {
  if (!followUp) return [];
  const said = new Map((overview?.follow_up?.comments ?? []).map((comment) => [comment.id, comment]));
  return followUp.comments.map((posted) => {
    const entry = said.get(posted.id);
    const where = entry?.path ? `${entry.path}${entry.line ? `:${entry.line}` : ""}` : null;
    return {
      id: posted.id,
      status: entry?.status ?? "unchecked",
      summary: entry?.summary ?? posted.body.split("\n").find((line) => line.trim() && line.trim() !== "AI comment (vetted)")?.trim() ?? posted.path,
      evidence: entry?.evidence ?? null,
      at: where,
      url: posted.url,
    };
  });
}

/** "3 of 4 addressed": the comments fixed or answered, of all the user posted. */
export const addressedText = (comments: YourComment[]) =>
  `${comments.filter((comment) => comment.status === "fixed" || comment.status === "answered").length} of ${comments.length} addressed`;

/** Your comments' body: the follow-up's summary, then each comment with its status word, what it
 * asked, the evidence, and a link to its thread on GitHub. */
export function YourComments(props: { store: PageStore; comments: YourComment[]; summary: string | null }) {
  return (
    <>
      <Show when={props.summary}>{(summary) => <p><Inline text={summary()} /></p>}</Show>
      <ul class="walk-your-comments">
        <For each={props.comments}>
          {(comment) => (
            <li data-status={comment.status}>
              <p>
                <strong class="walk-comment-status">{STATUS[comment.status]}</strong> <Inline text={comment.summary} />
                <Show when={comment.url}>
                  {(url) => (
                    <>
                      {" · "}
                      <a
                        class="w-link"
                        href={url()}
                        title="Open the comment's thread on GitHub"
                        onClick={(event) => {
                          event.preventDefault();
                          void props.store.openUrl(url()).catch(() => undefined);
                        }}
                      >
                        Thread
                      </a>
                    </>
                  )}
                </Show>
              </p>
              <Show when={comment.evidence}>
                {(evidence) => (
                  <p class="walk-comment-evidence">
                    <Show when={comment.at}>{(at) => <><code>{at()}</code>{" · "}</>}</Show>
                    <Inline text={evidence()} />
                  </p>
                )}
              </Show>
            </li>
          )}
        </For>
      </ul>
    </>
  );
}
