import { createSignal, untrack } from "solid-js";
import type { StatusReview } from "../protocol";

/** The review version the user last opened, the pull request's head then, and when. */
export type LastLook = { run: string; head: string | null; at: string };

/** A review as whooper-status lists it, with what the memory keys it by. */
type Reviewed = Pick<StatusReview, "run_id" | "repo" | "pr" | "pr_head_sha">;

/** The pull request a review belongs to, such as "example-org/widgets#101"; a review of local work
 * (pr null) is its own. */
const pullRequestKey = (review: Reviewed) => (review.pr === null ? review.run_id : `${review.repo}#${review.pr}`);
/** The version of the pull request that × hides the notice for: the review and the pull request's head, so a new commit or review brings it back. */
const sinceVersion = (review: Reviewed) => `${review.run_id}@${review.pr_head_sha ?? ""}`;

/** The walkthrough's sections, by their part's ID, that start folded until the user opens them. */
const FOLDED_AT_FIRST: ReadonlySet<string> = new Set(["checked"]);

export type ReviewMemory = ReturnType<typeof createReviewMemory>;

/**
 * What the page remembers about the user's reviews while Prompting Time keeps it loaded: the version
 * of each pull request's review they last opened, the versions whose "Changes since you last looked"
 * notice they hid, and, per run, the walkthrough's layers they marked read and whether its decision
 * bar opened; whether they hid the decision bar, which keeps it folded to its Decide button in every
 * review until they open it again; whether the walkthrough's navigator is folded; and which of the
 * walkthrough's sections are open, the same for every review: each starts open but "What Whooper
 * checked and didn't", which starts folded.
 *
 * Only in memory, so a reload, such as when Prompting Time restarts, forgets it all. Prompting Time
 * sandboxes the page to scripts only, which gives it an opaque origin, and an opaque origin has no
 * localStorage: reading it throws a SecurityError. Keeping it across reloads would take a Whooper
 * action that saves it in the state folder.
 */
export function createReviewMemory() {
  const lastOpened = new Map<string, LastLook>();
  const hidden = new Map<string, string>();
  const [navCollapsed, setNavCollapsed] = createSignal(false);
  const [decideHidden, setDecideHidden] = createSignal(false);
  const [openSections, setOpenSections] = createSignal<ReadonlyMap<string, boolean>>(new Map());
  return {
    /** Remembers that the user opened this version of the review now, and returns what they opened before, or null. */
    rememberLook(review: Reviewed, now = new Date()): LastLook | null {
      const key = pullRequestKey(review);
      const before = lastOpened.get(key) ?? null;
      lastOpened.set(key, { run: review.run_id, head: review.pr_head_sha, at: now.toISOString() });
      return before;
    },
    sinceHidden: (review: Reviewed) => hidden.get(pullRequestKey(review)) === sinceVersion(review),
    /** Hides the notice for this version of the pull request, or shows it again. */
    hideSince(review: Reviewed, hide: boolean) {
      if (hide) hidden.set(pullRequestKey(review), sinceVersion(review));
      else hidden.delete(pullRequestKey(review));
    },
    /** The layers marked read, by run. */
    readLayers: new Map<string, ReadonlySet<string>>(),
    /** The runs whose decision bar opened. */
    decided: new Set<string>(),
    /** Whether the user hid the decision bar; reaching a walkthrough's end then leaves it folded. */
    decideHidden,
    setDecideHidden,
    navCollapsed,
    setNavCollapsed,
    /** Whether the walkthrough's section `id`, such as "places", is open. */
    sectionOpen: (id: string) => openSections().get(id) ?? !FOLDED_AT_FIRST.has(id),
    /** Opens or folds section `id`; one already so stays as it is, so j pressed again redraws nothing. */
    setSectionOpen(id: string, open: boolean) {
      if (untrack(openSections).get(id) === open) return;
      setOpenSections((now) => new Map(now).set(id, open));
    },
  };
}
