import type { GithubReview, ListedReview, ListStacks, QueuedRequest } from "./protocol";
import { plural } from "./text";

/** The list a stack is in: Reviews', with the reviews wooper request queued, or Past reviews'. */
export type StackList = "reviews" | "past";

/** What a list read gives a stack panel: the list's rows, its stacks and the reviews of their PRs the
 * rows leave out, and for Reviews the queued requests. */
export type ListData = ListStacks & { reviews: ListedReview[]; requests?: QueuedRequest[] };

/** One PR of a whole stack as a list sees it: its place, bottom first; the title and draft its saved
 * stack gives, null without one; where Wooper has it, if anywhere: review, its newest review in
 * this list; request, a review wooper request queued for it (Reviews' only); elsewhere, its newest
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

/** Whether neither Wooper nor the user reviewed the PR: Wooper has no review of it, in the lists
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

/** The newest review of repo's PR pr that the page read: a row of a list, or, for a PR of a list's
 * stack, the one its rows leave out (stack_reviews). */
export const reviewOfPr = (lists: readonly (ListData | null)[], repo: string, pr: number): ListedReview | undefined =>
  lists.flatMap((list) => (list ? [...list.reviews, ...(list.stack_reviews ?? [])] : [])).find((review) => review.repo === repo && review.pr === pr);

/** The user's GitHub review of repo's PR pr, from any stack the page read the PR in; null without one. */
export function githubOf(lists: readonly (ListData | null)[], repo: string, pr: number): GithubReview | null {
  for (const list of lists)
    for (const stacks of Object.values(list?.stacks ?? {}))
      for (const stack of Object.values(stacks ?? {})) {
        const found = stack.prs.find((p) => p.repo === repo && p.pr === pr);
        if (found?.github) return found.github;
      }
  return null;
}

/** The PRs of stack `id` in `list`, bottom first, as wooper reviews gives them (`stacks`): every one
 * the reviews' saved stacks know, whether the list's rows show it or not, each where wooper reviews
 * says its newest review is (stack_reviews' list); null when the list gives no whole stack for id, so
 * only the list's own PRs have their places. A review of the list that the rows leave out, as one the search or a
 * page of Past reviews not read yet holds, counts as the list's. */
export function wholeStack(data: ListData, list: StackList, id: string): StackPr[] | null {
  const stack = data.stacks?.[list]?.[id];
  if (!stack) return null;
  const here = new Map<string, ListedReview>();
  const there = new Map<string, ListedReview>();
  const outside = new Map<string, ListedReview>();
  // A local review (pr null) is in no stack.
  for (const review of data.reviews) if (review.pr !== null) here.set(key(review.repo, review.pr), review);
  for (const review of data.stack_reviews ?? []) {
    if (review.pr === null) continue;
    const where = review.list === list ? here : review.list ? there : outside;
    if (!here.has(key(review.repo, review.pr))) where.set(key(review.repo, review.pr), review);
  }
  const requests = new Map(list === "past" ? [] : (data.requests ?? []).map((request) => [key(request.repo, request.pr), request]));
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
      github: p.github,
    };
  });
}

/** The PR on GitHub. */
export const prUrl = (repo: string, pr: number) => `https://github.com/${repo}/pull/${pr}`;
