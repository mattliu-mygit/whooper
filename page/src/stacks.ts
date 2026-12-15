import type { GithubReview, ListedReview, QueuedRequest, ReviewList } from "./protocol";
import { plural } from "./text";

/** The list a stack is in: Reviews', with the reviews whooper request queued, or Past reviews'. */
export type StackList = "reviews" | "past";

/** Whether a review is in list: Reviews' holds those with an item, Past reviews' those the user removed. */
export const inList = (review: ListedReview, list: StackList) => (list === "past" ? review.item === null : review.item !== null);

/** One PR of a whole stack as a list sees it: its place, bottom first; the title and draft its saved
 * stack gives, null without one; where Whooper has it, if anywhere: review, its newest review in
 * this list; request, a review whooper request queued for it (Reviews' only); elsewhere, its newest
 * review in the other list; outside, its newest review, which neither list holds, as one from before
 * the span; and github, the user's own review of it on GitHub, null without one. A PR with none of
 * these is one nobody reviewed. */
export interface StackPr {
  repo: string;
  pr: number;
  position: number;
  title: string | null;
  draft: boolean | null;
  review?: ListedReview;
  request?: QueuedRequest;
  elsewhere?: ListedReview;
  outside?: ListedReview;
  github: GithubReview | null;
}

/** Whether neither Whooper nor the user reviewed the PR: Whooper has no review of it, in the lists
 * or before their span, nor one queued, and the user has no review of it on GitHub. */
export const notReviewed = (p: StackPr) => !p.review && !p.request && !p.elsewhere && !p.outside && !p.github;

/** The user's GitHub review in a stack panel's words: "Approved", "Approved · 2 new commits since"
 * once the PR's head moved past the approval, "Commented", or "Changes requested". */
export function githubWords(review: GithubReview): string {
  if (review.state === "commented") return "Commented";
  if (review.state === "changes_requested") return "Changes requested";
  if (!review.head_moved) return "Approved";
  return `Approved · ${review.new_commits ? plural(review.new_commits, "new commit") : "new commits"} since`;
}

const key = (repo: string | null | undefined, pr: number) => `${repo ?? ""}#${pr}`;

/** The newest review of repo's PR pr that whooper reviews gives: in either list, or, for a PR of a
 * stack, the one the lists leave out (stack_reviews). */
export const reviewOfPr = (listed: ReviewList, repo: string, pr: number): ListedReview | undefined =>
  [...listed.reviews, ...(listed.stack_reviews ?? [])].find((review) => review.repo === repo && review.pr === pr);

/** The user's GitHub review of repo's PR pr, from any stack whooper reviews gives the PR in; null
 * without one. */
export function githubOf(listed: ReviewList, repo: string, pr: number): GithubReview | null {
  for (const stacks of Object.values(listed.stacks ?? {}))
    for (const stack of Object.values(stacks)) {
      const found = stack.prs.find((p) => p.repo === repo && p.pr === pr);
      if (found?.github) return found.github;
    }
  return null;
}

/** The PRs of stack `id` in `list`, bottom first, as whooper reviews gives them (`stacks`): every one
 * the reviews' saved stacks know, whether the list shows it or not; null from an older Whooper, which
 * gives only the list's own PRs their places. */
export function wholeStack(listed: ReviewList, list: StackList, id: string): StackPr[] | null {
  const stack = listed.stacks?.[list]?.[id];
  if (!stack) return null;
  const here = new Map<string, ListedReview>();
  const there = new Map<string, ListedReview>();
  // A local review (pr null) is in no stack.
  for (const review of listed.reviews) if (review.pr !== null) (inList(review, list) ? here : there).set(key(review.repo, review.pr), review);
  const outside = new Map((listed.stack_reviews ?? []).flatMap((review) => (review.pr === null ? [] : [[key(review.repo, review.pr), review] as const])));
  const requests = new Map(list === "past" ? [] : (listed.requests ?? []).map((request) => [key(request.repo, request.pr), request]));
  return stack.prs.map((p, i) => {
    const k = key(p.repo, p.pr);
    const review = here.get(k);
    const request = review ? undefined : requests.get(k);
    const elsewhere = review || request ? undefined : there.get(k);
    return {
      repo: p.repo,
      pr: p.pr,
      position: i + 1,
      title: p.title,
      draft: p.draft,
      review,
      request,
      elsewhere,
      outside: review || request || elsewhere ? undefined : outside.get(k),
      github: p.github ?? null,
    };
  });
}

/** The PR on GitHub. */
export const prUrl = (repo: string, pr: number) => `https://github.com/${repo}/pull/${pr}`;
