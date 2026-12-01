import type { ListedReview, QueuedRequest, ReviewList } from "./protocol";

/** The list a stack is in: Reviews', with the reviews whooper request queued, or Past reviews'. */
export type StackList = "reviews" | "past";

/** Whether a review is in list: Reviews' holds those with an item, Past reviews' those the user removed. */
export const inList = (review: ListedReview, list: StackList) => (list === "past" ? review.item === null : review.item !== null);

/** One PR of a whole stack as a list sees it: its place, bottom first; the title and draft its saved
 * stack gives, null without one; and where Whooper has it, if anywhere: review, its newest review in
 * this list; request, a review whooper request queued for it (Reviews' only); elsewhere, its newest
 * review in the other list. A PR with none of the three is one Whooper never reviewed. */
export interface StackPr {
  repo: string;
  pr: number;
  position: number;
  title: string | null;
  draft: boolean | null;
  review?: ListedReview;
  request?: QueuedRequest;
  elsewhere?: ListedReview;
}

/** Whether Whooper has no review of the PR in either list, nor one queued. */
export const notReviewed = (p: StackPr) => !p.review && !p.request && !p.elsewhere;

/** The PRs of stack `id` in `list`, bottom first, as whooper reviews gives them (`stacks`): every one
 * the reviews' saved stacks know, whether the list shows it or not; null from an older Whooper, which
 * gives only the list's own PRs their places. */
export function wholeStack(listed: ReviewList, list: StackList, id: string): StackPr[] | null {
  const stack = listed.stacks?.[list]?.[id];
  if (!stack) return null;
  const key = (repo: string | null | undefined, pr: number) => `${repo ?? ""}#${pr}`;
  const here = new Map<string, ListedReview>();
  const there = new Map<string, ListedReview>();
  for (const review of listed.reviews) (inList(review, list) ? here : there).set(key(review.repo, review.pr), review);
  const requests = new Map(list === "past" ? [] : (listed.requests ?? []).map((request) => [key(request.repo, request.pr), request]));
  return stack.prs.map((p, i) => {
    const k = key(p.repo, p.pr);
    const review = here.get(k);
    const request = review ? undefined : requests.get(k);
    return {
      repo: p.repo,
      pr: p.pr,
      position: i + 1,
      title: p.title,
      draft: p.draft,
      review,
      request,
      elsewhere: review || request ? undefined : there.get(k),
    };
  });
}

/** The PR on GitHub. */
export const prUrl = (repo: string, pr: number) => `https://github.com/${repo}/pull/${pr}`;
