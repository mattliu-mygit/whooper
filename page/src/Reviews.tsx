import { createMemo, createSignal, flush, For, onCleanup, onSettled, Show, untrack } from "solid-js";
import type { JSX } from "@solidjs/web";
import {
  Button,
  ChevronDownIcon,
  ChevronRightIcon,
  ConfirmDialog,
  EllipsisIcon,
  Menu,
  SearchIcon,
  StatusDot,
  type MenuItem,
} from "solid-ditto";
import manifest from "../../prompting-time-plugin.json";
import { Details, providerName } from "./Details";
import type { Dot, ListedReview, ListStack, Progress, QueuedRequest, QueuedReview, StatusItem, StatusReview } from "./protocol";
import type { Outcome, PageStore, QueueTo, Span } from "./store";
import { createFeedback, FeedbackLine, LineView, message, type Line } from "./feedback";
import { overlayOpen, typing } from "./keys";
import { RequestReview } from "./RequestReview";
import { findKey } from "./review/find";
import type { StackPanelState } from "./StackPanel";
import { notReviewed, prUrl, wholeStack, type StackList, type StackPr } from "./stacks";
import { TabHeader } from "./TabHeader";
import { plural, PROGRESS_TICK_MS, progressWords, reviewedRef, shortDate, sizeWords, startedText, startOf, startWords } from "./text";

/** Six dots, the handle that drags a row to another place, drawn as solid-ditto draws its icons. */
function GripIcon() {
  return (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <circle cx="9" cy="5" r="1" />
      <circle cx="9" cy="12" r="1" />
      <circle cx="9" cy="19" r="1" />
      <circle cx="15" cy="5" r="1" />
      <circle cx="15" cy="12" r="1" />
      <circle cx="15" cy="19" r="1" />
    </svg>
  );
}

/** The groups prompting-time-plugin.json declares for status format 2, the ones that wait on the user
 * first, then by their order: the Reviews tab's sections, in that order. */
export const GROUPS = [...manifest.status.groups].sort((a, b) => Number(b.needs_you) - Number(a.needs_you) || a.order - b.order);

/** The dot beside a group's name in its section's header: the dot whooper-status gives most of the
 * group's reviews, green for Ready to approve, orange for Needs a look, red for Review failed, and the
 * dot of work under way, which has no color, for Reviewing; none for the others. */
const GROUP_DOTS: Record<string, Dot> = { ready: "success", look: "attention", failed: "error", reviewing: "running" };

/** How many of the items are in a group the manifest marks needs_you: the reviews waiting on the user. */
export function waitingOnYou(items: readonly StatusItem[]): number {
  return items.filter((item) => GROUPS.find((g) => g.id === item.group)?.needs_you).length;
}

/** How many reviews wait on the user: of whooper-reviews' list, which holds every one however old,
 * or until it arrives, of whooper-status's items, at most 50. */
export function waitingCount(store: PageStore): number {
  const listed = store.state.listed;
  if (listed) return waitingOnYou(listed.reviews.flatMap((review) => (review.item ? [review.item] : [])));
  return store.state.status ? waitingOnYou(store.state.status.items) : 0;
}

/** The spans the lists offer, as the span menu names them and a list's count words them. */
const SPANS: { value: Span; label: string; words: string }[] = [
  { value: "today", label: "Today", words: "from today" },
  { value: "week", label: "Last 7 days", words: "from the last 7 days" },
  { value: "month", label: "Last 30 days", words: "from the last 30 days" },
  { value: "all", label: "All time", words: "" },
];
const spanOf = (span: Span) => SPANS.find((s) => s.value === span)!;

/** How many rows a section shows at first, and how many more each Show more adds, until all show. */
const FIRST_ROWS = 10;
const MORE_ROWS = 50;

/** What one list keeps while a review is open, so Back, or an approval's return, finds it as it was:
 * the row j and k selected, the rows checked, the sections folded, how many rows each section shows,
 * which a new search or span starts over at FIRST_ROWS, and how far the list was scrolled. */
function createListView() {
  const [selected, setSelected] = createSignal<string | null>(null);
  const [checked, setChecked] = createSignal<ReadonlySet<string>>(new Set());
  let scrolled = 0;
  const [folded, setFolded] = createSignal<ReadonlySet<string>>(new Set());
  const [limits, setLimits] = createSignal<Readonly<Record<string, number>>>({});
  return {
    selected,
    setSelected,
    checked,
    setChecked,
    scrolled: () => scrolled,
    setScrolled: (top: number) => {
      scrolled = top;
    },
    folded: (section: string) => folded().has(section),
    // From the folds as last written, which a read of folded() shows only after the next flush, so
    // two folds in one handler both hold.
    setFolded: (section: string, fold: boolean) =>
      setFolded((now) => {
        const next = new Set(now);
        if (fold) next.add(section);
        else next.delete(section);
        return next;
      }),
    limit: (section: string) => limits()[section] ?? FIRST_ROWS,
    setLimit: (section: string, limit: number) => setLimits({ ...limits(), [section]: limit }),
    restart: () => setLimits({}),
  };
}
export type ListView = ReturnType<typeof createListView>;

/** What the Reviews and Past reviews tabs keep while a review is open, so Back finds the lists as they
 * were: each one's search and view, and whether Reviews shows the older reviews that still wait on the
 * user. A new search, span, or choice of the older reviews starts every section over at FIRST_ROWS rows. */
export function createListFilters() {
  const [query, setQuery] = createSignal("");
  const [pastQuery, setPastQuery] = createSignal("");
  const [older, setOlder] = createSignal(false);
  const reviews = createListView();
  const past = createListView();
  const restart = () => {
    reviews.restart();
    past.restart();
  };
  return {
    query,
    setQuery: (value: string) => (setQuery(value), restart()),
    pastQuery,
    setPastQuery: (value: string) => (setPastQuery(value), restart()),
    older,
    setOlder: (value: boolean) => (setOlder(value), restart()),
    reviews,
    past,
    restart,
  };
}
export type ListFilters = ReturnType<typeof createListFilters>;

/** One row of a list: a review, and the actions its ⋯ menu offers. Its section says its status. */
interface Row {
  id: string;
  /** Where its PR sits in a stack of the list's PRs, when it is in one. */
  stack?: ListStack | null;
  route: string;
  title: string;
  detail: string;
  /** The PR's author, whose "@name" detail holds, which a stack's group by one author leaves to its
   * header; null when unknown. */
  author?: string | null;
  /** The PR's size, "+78 −1 · 2 files", which the detail line gives after detail; null when unknown. */
  size: string | null;
  /** The day its review started, for a review from before today. */
  day: string | null;
  /** What the search looks in: the title, the repo, the PR number, and the author. */
  text: string;
  menu: RowAction[];
  /** Whether its review still runs, which keeps Remove and Rerun from it. */
  running: boolean;
  /** Whether it reviews local work, which has no PR. */
  local?: boolean;
  /** The provider its review ran on, such as coreweave, which its detail line starts with; none for
   * one that ran on this Mac. */
  provider?: string | null;
  /** For a review that waits to start, its PR, owner/repo#12, which Take off the queue names. */
  queuedPr?: string;
  /** Its PR, owner/repo#12, which says where a drag moved it; none for local work. */
  pr?: string;
  /** A running review's progress, and the words of its detail that the page replaces with what the
   * progress says now, "Agent · 12 min · last activity 20 s ago". */
  progress?: { words: string; value: Progress };
  /** The PR on GitHub, which the row opens instead of a route: a review whooper request queued that
   * has no review of its own yet, or a queued review. */
  url?: string;
  /** The run its actions name, when that is not its id: a queued review's PR's newest review, or a
   * request's PR, owner/repo#12, which has no review yet. */
  runId?: string;
  /** For a review that waits to start in Reviewing, its PR, owner/repo#123, which a move in the queue
   * names, and which round starts it, which a move keeps (QueuedReview's when). */
  queue?: { pr: string; when: NonNullable<QueuedReview["when"]> };
}

/** The reviews of one status, as a list shows them under one header: its dot, name, and rows. */
interface Section {
  id: string;
  title: string;
  dot: Dot;
  /** Every review of its status, which its header counts and acts on. */
  rows: Row[];
  /** How many of its rows wait to start, which Reviewing's header counts apart, "Reviewing · 3 · 5 queued". */
  queued?: number;
}

/** A section's header after its name: how many rows it holds, or for Reviewing, how many run and how
 * many wait to start, "3 · 5 queued", "5 queued", or "3". */
function countOf(section: Section): string {
  const queued = section.queued ?? 0;
  const running = section.rows.length - queued;
  if (queued === 0) return `${running}`;
  return running === 0 ? `${queued} queued` : `${running} · ${queued} queued`;
}

/** The reviews of one stack of PRs that one section holds, which it shows as one group: id, the
 * bottom PR's owner/repo#123; section, the section's id; base, the branch the bottom PR merges into;
 * size, how many PRs the whole stack has; rows, bottom first; others, how many of the stack's reviews
 * each other section holds, in the sections' order; elsewhere, how many the other list holds; gaps,
 * for each row after the first, the PRs nobody reviewed between it and the row before;
 * unreviewed, how many PRs of the whole stack neither Whooper nor the user on GitHub reviewed; and hidden, how many of the
 * list's PRs of the stack the search or the span leaves out. */
interface StackGroup {
  id: string;
  section: string;
  base: string;
  size: number;
  rows: Row[];
  /** The author of each of its rows when one wrote them all, which its header says in place of each
   * row's line; null otherwise. */
  author: string | null;
  others: { section: string; title: string; count: number }[];
  elsewhere: number;
  gaps: Map<string, StackPr[]>;
  unreviewed: number;
  hidden: number;
}

/** What a section shows, in order: a row, or a stack's group. */
type Entry = { row: Row; group?: undefined } | { group: StackGroup; row?: undefined };

/** A section as a list shows it: entries, its rows outside any stack and its stacks' groups. */
interface ShownSection extends Section {
  entries: Entry[];
}

/**
 * Groups the reviews of each stack by section: in each section, the stack's reviews of that status
 * form one group, in the place of the section's newest of them, bottom first. A stack whose reviews
 * fall in three sections shows as three groups, each of which says where the others are, so each
 * section shows, counts, and acts on its own status's reviews alone. A group of one review still
 * shows as a group, so the row keeps its place in the stack, "2 of 4"; a review whose stack's other
 * PRs the search or the span leaves out, and that Whooper has no other PR of, shows as a plain row.
 * whole gives each stack's PRs as whooper reviews gives them, those the list leaves out among them,
 * or null from an older Whooper.
 */
function groupStacks(sections: Section[], whole: (id: string) => StackPr[] | null): ShownSection[] {
  // Each stack's reviews, by stack id, then by section id.
  const stacks = new Map<string, Map<string, Row[]>>();
  for (const section of sections) {
    for (const row of section.rows) {
      if (!row.stack) continue;
      const bySection = stacks.get(row.stack.id) ?? new Map<string, Row[]>();
      stacks.set(row.stack.id, bySection.set(section.id, [...(bySection.get(section.id) ?? []), row]));
    }
  }
  /** How many of a stack's reviews the sections hold. */
  const listed = (bySection: Map<string, Row[]>) => [...bySection.values()].reduce((sum, rows) => sum + rows.length, 0);
  return sections.map((section) => {
    const entries: Entry[] = [];
    const placed = new Set<string>();
    for (const row of section.rows) {
      const stack = row.stack;
      const bySection = stack ? stacks.get(stack.id) : undefined;
      const prs = stack ? whole(stack.id) : null;
      const known = prs ? prs.filter((p) => !notReviewed(p)).length : bySection ? listed(bySection) : 0;
      if (!stack || !bySection || known < 2) {
        entries.push({ row });
        continue;
      }
      if (placed.has(stack.id)) continue;
      placed.add(stack.id);
      const others = sections
        .filter((other) => other.id !== section.id && bySection.has(other.id))
        .map((other) => ({ section: other.id, title: other.title, count: bySection.get(other.id)!.length }));
      const rows = [...bySection.get(section.id)!].sort((a, b) => a.stack!.position - b.stack!.position);
      const gaps = new Map<string, StackPr[]>();
      rows.forEach((at, i) => {
        if (!prs || i === 0) return;
        const between = prs.filter((p) => notReviewed(p) && p.position > rows[i - 1].stack!.position && p.position < at.stack!.position);
        if (between.length > 0) gaps.set(at.id, between);
      });
      const own = prs ? prs.filter((p) => p.review || p.request).length : stack.size;
      entries.push({
        group: {
          id: stack.id,
          section: section.id,
          base: stack.bottom_base_ref,
          size: stack.size,
          rows,
          author: rows.length > 1 && rows[0].author && rows.every((r) => r.author === rows[0].author) ? rows[0].author : null,
          others,
          elsewhere: prs ? prs.filter((p) => p.elsewhere).length : 0,
          gaps,
          unreviewed: prs ? prs.filter(notReviewed).length : 0,
          hidden: Math.max(0, own - listed(bySection)),
        },
      });
    }
    return { ...section, entries };
  });
}

export type RowAction = "park" | "unpark" | "done" | "undone" | "stop" | "remove" | "restore" | "retry" | "anyway" | "start" | "unqueue" | "rewrite";

/** What each row action calls, and how its notice words what it did: `what` is the review's quoted
 * title, or "3 reviews". Park and Remove offer Undo, which is Unpark and Restore. `counted` puts how
 * many it acts on into its label, as countedLabel words it. When the page asks before it runs on
 * several reviews, the question is `question`'s, else `counted`'s, "Rerun 4 reviews?", under it `asks` says what it does,
 * and the button is `verb` and the count, "Rerun 4 reviews". */
export const ACTIONS: Record<
  RowAction,
  {
    label: string;
    counted(count: string): string;
    /** The confirmation's question, "Remove 4 reviews from the list?", where `counted` and "?" says too little. */
    question?(count: string): string;
    verb: string;
    asks: string;
    /** What `asks` says instead when every review it runs on is of local work, which has no PR. */
    asksLocal?: string;
    command: "park" | "done" | "stop" | "remove" | "retry" | "review-anyway" | "start-now" | "unqueue" | "rewrite-places";
    flags: string[];
    done(what: string, outcomes: Outcome[]): string;
    /** What the list's line says the moment the action is pressed, for `what` of `count` reviews. */
    pending(what: string, count: number): string;
    /** What a row's detail line adds while the action runs on it. */
    row: string;
    undo?: RowAction;
  }
> = {
  park: {
    label: "Park",
    counted: (count) => `Park ${count}`,
    verb: "Park",
    asks: "They move to Parked with nothing posted to GitHub, a review that still runs stops, and Whooper reviews their pull requests again only after Unpark or a Rerun, whatever new commits or requests come in.",
    command: "park",
    flags: [],
    done: (what) => `Parked ${what}.`,
    pending: (what) => `Parking ${what}…`,
    row: "parking…",
    undo: "unpark",
  },
  unpark: {
    label: "Unpark",
    counted: (count) => `Unpark ${count}`,
    verb: "Unpark",
    asks: "They go back to the sections they were in before the park, and Whooper reviews their pull requests again when new commits or requests come in.",
    command: "park",
    flags: ["--undo"],
    done: (what, outcomes) => `${what} ${outcomes.length === 1 ? "is" : "are"} no longer parked.`,
    pending: (what) => `Unparking ${what}…`,
    row: "unparking…",
  },
  // Mark done, for a review the user is finished with without posting it: whooper done holds its PR
  // at the head it reviewed, and new commits bring a re-review.
  done: {
    label: "Mark done",
    counted: (count) => `Mark ${count} done`,
    verb: "Mark done",
    asks: "They move to Done with nothing posted to GitHub, and Whooper reviews their pull requests again only after new commits or a Rerun.",
    command: "done",
    flags: [],
    done: (what) => `Marked ${what} done.`,
    pending: (what) => `Marking ${what} done…`,
    row: "marking done…",
    undo: "undone",
  },
  undone: {
    label: "Not done",
    counted: (count) => `Mark ${count} not done`,
    verb: "Mark not done",
    asks: "They go back to the sections they were in before they were marked done.",
    command: "done",
    flags: ["--undo"],
    done: (what, outcomes) => `${what} ${outcomes.length === 1 ? "is" : "are"} no longer marked done.`,
    pending: (what) => `Unmarking ${what} as done…`,
    row: "unmarking done…",
  },
  // Stop, for a review that stalled: whooper stop stops it, and the next round retries it, as any
  // failed review.
  stop: {
    label: "Stop",
    counted: (count) => `Stop ${count}`,
    verb: "Stop",
    asks: "Their reviews stop and move to Review failed, and the next round retries them, as any failed review; Park holds one back instead.",
    command: "stop",
    flags: [],
    done: (what) => `Stopped ${what}.`,
    pending: (what) => `Stopping ${what}…`,
    row: "stopping…",
  },
  restore: {
    label: "Restore to the list",
    counted: (count) => `Restore ${count} to the list`,
    verb: "Restore",
    asks: "They go back to Reviews, in their sections, and the next round reviews any that were waiting for one.",
    command: "remove",
    flags: ["--undo"],
    done: (what) => `Restored ${what} to the list.`,
    pending: (what) => `Restoring ${what} to the list…`,
    row: "restoring…",
  },
  // Rerun calls the manifest's retry action, which keeps its name from before the rename. whooper
  // rerun queues each review and asks whooper run to start it now; its lines say which started and
  // which wait for a free slot or a resume.
  retry: {
    label: "Rerun",
    counted: (count) => `Rerun ${count}`,
    verb: "Rerun",
    asks: "Whooper reviews each of their pull requests again now, at the head it has now, as many at once as it runs, and each new review replaces the one it reruns. A rerun has no Undo.",
    command: "retry",
    flags: [],
    done: (what, outcomes) => startedText(outcomes.map((outcome) => startOf(outcome.printed!)), "rerun", what),
    pending: (what, count) => (count === 1 ? `Starting a rerun of ${what}…` : `Starting ${plural(count, "rerun")}…`),
    row: "starting rerun…",
  },
  // Review anyway, for a review the agent declined: a full review that the agent may not skip.
  anyway: {
    label: "Review anyway",
    counted: (count) => `Review anyway ${count}`,
    verb: "Review anyway",
    asks: "Whooper reviews each of their pull requests in full now, at the head it has now, though the review agent skipped them before, and each new review replaces the one it skipped. It has no Undo.",
    command: "review-anyway",
    flags: [],
    done: (what, outcomes) => startedText(outcomes.map((outcome) => startOf(outcome.printed!)), "full review", what),
    pending: (what, count) => (count === 1 ? `Starting a full review of ${what}…` : `Starting ${plural(count, "full review")}…`),
    row: "starting full review…",
  },
  // Start now, for a review whose PR has a re-review or follow-up queued for the next scheduled round:
  // whooper start asks whooper run to start it now, whatever the hours.
  start: {
    label: "Start now",
    counted: (count) => `Start ${count} now`,
    verb: "Start now",
    asks: "Whooper starts the re-review or follow-up queued for each of their pull requests now, instead of in the next scheduled round.",
    command: "start-now",
    flags: [],
    done: (what, outcomes) => startedText(outcomes.map((outcome) => startOf(outcome.printed!)), "queued review", what),
    pending: (what, count) => (count === 1 ? `Starting the queued review of ${what}…` : `Starting ${plural(count, "queued review")}…`),
    row: "starting…",
  },
  // Take off the queue, for a review that waits to start: it doesn't start now, and the next poll,
  // sync, or request may queue its PR again.
  unqueue: {
    label: "Take off the queue",
    counted: (count) => `Take ${count} off the queue`,
    verb: "Take off",
    asks: "Their reviews don't start now. The next poll, sync, or request may queue them again.",
    command: "unqueue",
    flags: [],
    done: (what) => `Took ${what} off the queue.`,
    pending: (what) => `Taking ${what} off the queue…`,
    row: "taking off the queue…",
  },
  // Rewrite places, for a review whose places to look are from before each said what the code is
  // for, what could go wrong, and what to check. whooper rewrite-places runs as many at once as
  // reviews run and queues the rest; it takes the agent a minute or more for each.
  rewrite: {
    label: "Rewrite places",
    counted: (count) => `Rewrite places of ${count}`,
    verb: "Rewrite places of",
    asks: "Whooper's agent rewrites each review's places to look in plain words, keeping their lines.",
    command: "rewrite-places",
    flags: [],
    done: (what) => `Rewrote the places of ${what} in plain words.`,
    pending: (what, count) => (count === 1 ? `Rewriting the places of ${what}…` : `Rewriting the places of ${plural(count, "review")}, a few at a time…`),
    row: "rewriting places…",
  },
  // Remove, which takes reviews off the lists, comes last in each menu and bar, after the actions
  // that keep them there.
  remove: {
    label: "Remove",
    counted: (count) => `Remove ${count}`,
    question: (count) => `Remove ${count} from the list?`,
    verb: "Remove",
    asks: "They move to Past reviews, where Restore puts them back, and Whooper reviews their pull requests again only after a new review request or a Rerun. Their files stay.",
    asksLocal: "They move to Past reviews, where Restore puts them back. Their files stay.",
    command: "remove",
    flags: [],
    done: (what) => `Removed ${what} from the list.`,
    pending: (what) => `Removing ${what} from the list…`,
    row: "removing…",
    undo: "restore",
  },
};
const ORDER = Object.keys(ACTIONS) as RowAction[];

/** The action a section's header shows as a link, with how many reviews it runs on, "Rerun all 4",
 * beside its ⋯ menu, which holds the rest. Ready to approve and Needs a look have none. */
const LINKED: Record<string, RowAction> = { failed: "retry", "not-reviewed": "anyway", reviewing: "park", waiting: "park", parked: "remove", done: "remove", local: "remove", removed: "restore" };

/** What a drag of a row from one section to another runs, by where the row is, Reviewing's split into
 * its running and its queued rows, and the section it is dropped on: Reviewing's queue reruns it, Parked
 * parks it, and Ready to approve, Needs a look, and Done take it out of the queue, unpark it, or mark it
 * done. Which of Ready to approve and Needs a look a review lands in comes from its review, not the
 * drop. A drop the table, or the row's ⋯ menu, has no action for does nothing. */
const MOVES: Record<string, Partial<Record<string, RowAction>>> = {
  ready: { parked: "park", reviewing: "retry", done: "done" },
  look: { parked: "park", reviewing: "retry", done: "done" },
  queued: { parked: "park", ready: "unqueue", look: "unqueue", done: "unqueue" },
  parked: { reviewing: "retry", ready: "unpark", look: "unpark", done: "done" },
  done: { parked: "park", reviewing: "retry" },
  running: { parked: "park" },
  failed: { parked: "park", reviewing: "retry" },
  "not-reviewed": { parked: "park", reviewing: "anyway" },
  waiting: { parked: "park", reviewing: "retry" },
  // A parked request with no review: unparked, it goes back to the queue, not to Ready or Needs a look.
  "parked request": { reviewing: "retry" },
};

/** An action's label for the `fit` of `total` reviews it runs on: its plain label for one review,
 * "Rerun all 7" when it fits each of them, else "Rerun 5 of 7". */
function countedLabel(action: RowAction, fit: number, total: number): string {
  if (total === 1) return ACTIONS[action].label;
  return ACTIONS[action].counted(fit === total ? `all ${total}` : `${fit} of ${total}`);
}

/** Whether every word of query is in text, ignoring case; "#133" and "133" both find PR 133. */
export function matches(query: string, text: string): boolean {
  const haystack = text.toLowerCase();
  return query
    .toLowerCase()
    .split(/\s+/)
    .filter(Boolean)
    .every((word) => haystack.includes(word));
}

const searchText = (title: string, detail: string, review: StatusReview | undefined) =>
  [title, detail, review?.repo, review?.pr != null ? `#${review.pr}` : null, review?.author ? `@${review.author}` : null].filter(Boolean).join(" ");

const quoted = (title: string) => `“${title}”`;
/** What the words for an action's reviews read of each: its title, and whether its review still runs. */
type Named = Pick<Row, "title" | "running">;
/** The reviews an action runs on, in its words: the review's quoted title, or "3 reviews". */
export const whatOf = (rows: Named[]) => (rows.length === 1 ? quoted(rows[0].title) : `${rows.length} reviews`);

/** The day a review started, as a row shows it, when that was before today; null for today's. */
const earlierDay = (iso: string) => (new Date(iso).toDateString() === new Date().toDateString() ? null : shortDate(iso));

/** A review of whooper-reviews that has a status format 2 item: its PR's newest, not removed. */
type Current = ListedReview & { item: StatusItem };

/** Whether review started in the span whooper-reviews listed, rather than before it, as one that waits on the user. */
function inSpan(store: PageStore, review: ListedReview): boolean {
  const since = store.state.listed?.since;
  return !since || Date.parse(review.started_at) >= Date.parse(since);
}

/** The words for "reviews from today" in a list's count: "73 reviews from today", "12 reviews from the
 * last 7 days", or "No reviews from today". */
function countWords(total: number, noun: string, span: Span): string {
  const words = spanOf(span).words;
  return (total === 0 ? `No ${noun}s ${words}` : `${plural(total, noun)} ${words}`).trim();
}

/** A list with nothing to show: that nothing matches the search, or a button that widens the span. */
function Nothing(props: { store: PageStore; filters: ListFilters; filtered: boolean; noun: string }) {
  const wider = () => SPANS[SPANS.findIndex((span) => span.value === props.store.state.span) + 1];
  return (
    <Show when={!props.filtered} fallback={`No ${props.noun}s match.`}>
      <Show when={wider()}>
        {(next) => (
          <button
            type="button"
            class="w-link"
            onClick={() => {
              props.store.setSpan(next().value);
              props.filters.restart();
            }}
          >
            Show the {next().label.toLowerCase()}
          </button>
        )}
      </Show>
    </Show>
  );
}

/**
 * The Reviews tab at /, which Prompting Time opens from Whooper's name: the newest review of each pull
 * request that whooper-reviews lists for the span, Today until the user picks Last 7 days, Last 30
 * days, or All time, in one section per group of status format 2, those that wait on the user first,
 * each newest first, with a search by title, repo, PR number, or author. The reviews from before the
 * span that still wait on the user fold to one line that counts them, which Show them opens into their
 * sections, so the span leaves none out unsaid. Each row opens its review, and its ⋯ menu parks it or
 * unparks it, reruns it, or removes it from the list, as a section's link and menu do for all of
 * its reviews and the bar for the reviews the user selects. Removed reviews move to Past reviews, which
 * restores them.
 */
export function ReviewsTab(props: { store: PageStore; filters: ListFilters; stackPanel: StackPanelState }) {
  const store = props.store;
  const f = props.filters;
  const rowOf = (review: Current): Row => {
    const item = review.item;
    const actions = item.actions ?? [];
    const menu: RowAction[] = [];
    if (actions.includes("park")) menu.push("park");
    else if (review.hold === "parked") menu.push("unpark");
    if (actions.includes("done")) menu.push("done");
    else if (review.hold === "done") menu.push("undone");
    if (actions.includes("stop")) menu.push("stop");
    if (actions.includes("retry")) menu.push("retry");
    if (actions.includes("review-anyway")) menu.push("anyway");
    if (actions.includes("start-now")) menu.push("start");
    if (actions.includes("rewrite-places")) menu.push("rewrite");
    if (actions.includes("remove")) menu.push("remove");
    // A review whose submit the user confirmed says so, and offers nothing, until it posted.
    const sending = store.state.sending.includes(review.run_id);
    return {
      id: item.id,
      stack: review.stack,
      route: item.route,
      title: item.title,
      detail: sending ? ["Sending…", item.detail].filter(Boolean).join(" · ") : (item.detail ?? ""),
      author: review.author,
      size: sizeWords(review),
      day: earlierDay(review.started_at),
      text: searchText(item.title, item.detail ?? "", review),
      menu: sending ? [] : menu,
      running: review.outcome === "running",
      local: !!review.local,
      provider: review.provider,
      pr: review.local || !review.repo ? undefined : `${review.repo}#${review.pr}`,
      progress: review.progress && item.progress_words ? { words: item.progress_words, value: review.progress } : undefined,
    };
  };
  const current = () => (store.state.listed?.reviews ?? []).filter((review): review is Current => review.item !== null);
  const found = (reviews: Current[]) =>
    reviews.filter((review) => matches(f.query(), searchText(review.item.title, review.item.detail ?? "", review)));
  // The store replaces the list whole on each read, so what derives from it tracks the list and the
  // filters, not each review's fields, which for a long span number in the thousands.
  const derive = <T,>(compute: () => T) =>
    createMemo(() => {
      void [store.state.listed, store.state.sending, f.query(), f.older()];
      return untrack(compute);
    });
  // The reviews of the span, and the older ones that wait on the user, that the search finds.
  const recent = derive(() => found(current().filter((review) => inSpan(store, review))));
  const older = derive(() => found(current().filter((review) => !inSpan(store, review))));
  // The reviews whooper request queued for PRs with no review yet, in Reviewing: "Review starting… ·
  // 2 of 4 in stack", or in Parked once the user parks one, each opening its PR on GitHub; two or more
  // of one stack show as its group.
  const requestRow = (request: QueuedRequest): { at: number; pr: string; group: string; row: Row } => {
    const title = request.title ?? `${request.repo}#${request.pr}`;
    const detail = [
      `${request.repo.split("/").pop()}#${request.pr}`,
      request.author ? `@${request.author}` : null,
      // An older Whooper says only whether the round that runs reviews it.
      request.words ?? (request.runs_now ? startWords("Review", "starting") : "Queued · next round"),
      // Its place in the stack the request read, unless the list shows it in a stack, which says its
      // place there.
      request.stack ? null : request.stack_words,
    ]
      .filter(Boolean)
      .join(" · ");
    const group = request.group ?? "reviewing";
    const actions = request.actions ?? ["unqueue"];
    // Park, unpark, and rerun name its PR, as it has no run; a parked one shows in Parked.
    const menu: RowAction[] = [];
    if (actions.includes("park")) menu.push("park");
    else if (group === "parked") menu.push("unpark");
    if (actions.includes("unqueue")) menu.push("unqueue");
    if (actions.includes("retry")) menu.push("retry");
    return {
      at: request.queued_at ? Date.parse(request.queued_at) : 0,
      pr: `${request.repo}#${request.pr}`,
      group,
      row: {
        id: `request:${request.repo}#${request.pr}`,
        stack: request.stack,
        route: "",
        url: request.url,
        title,
        detail,
        author: request.author,
        size: sizeWords(request),
        day: null,
        text: `${title} ${detail}`,
        menu,
        running: false,
        queuedPr: `${request.repo}#${request.pr}`,
        pr: `${request.repo}#${request.pr}`,
        runId: `${request.repo}#${request.pr}`,
      },
    };
  };
  // The reviews that start soon, in Reviewing under the reviews that run, in the order they start:
  // "follow-up · 2 ahead", each opening its PR on GitHub, with Start
  // now while it can start. A PR whose own review or request already shows in Reviewing, as a queued
  // rerun or a review that waits, keeps that row alone.
  const queuedRow = (queued: QueuedReview): { at: number; pr: string; row: Row } => {
    const name = `${queued.repo}#${queued.pr}`;
    const title = queued.title ?? name;
    const detail = [`${queued.repo.split("/").pop()}#${queued.pr}`, queued.author ? `@${queued.author}` : null, queued.words].filter(Boolean).join(" · ");
    return {
      at: 0,
      pr: name,
      row: {
        id: `queued:${name}`,
        route: "",
        url: queued.url,
        runId: queued.run_id ?? undefined,
        title,
        detail,
        size: null,
        day: null,
        text: `${title} ${detail} ${name}`,
        // Park parks its PR, whose newest review then shows in Parked.
        menu: [...(queued.can_start && queued.run_id ? ["start" as const] : []), "unqueue", ...(queued.run_id ? ["park" as const] : [])],
        running: false,
        queuedPr: name,
        pr: name,
        queue: queued.when ? { pr: name, when: queued.when } : undefined,
      },
    };
  };
  const sections = derive(() => {
    const listed = [...recent(), ...(f.older() ? older() : [])];
    const requests = (store.state.listed?.requests ?? []).map(requestRow).filter(({ row }) => matches(f.query(), row.text));
    const queue = store.state.listed?.queued ?? [];
    const place = new Map(queue.map((q, i) => [`${q.repo}#${q.pr}`, i]));
    return GROUPS.map((group): Section => {
      const own = [
        ...listed
          .filter((review) => review.item.group === group.id)
          .map((review) => ({ at: Date.parse(review.item.updated_at), pr: `${review.repo}#${review.pr}`, row: rowOf(review) })),
        ...requests.filter((request) => request.group === group.id),
      ];
      if (group.id !== "reviewing") {
        return { id: group.id, title: group.title, dot: GROUP_DOTS[group.id] ?? "idle", rows: own.sort((a, b) => b.at - a.at).map(({ row }) => row) };
      }
      // A review's own row that waits in the queue, such as a queued rerun's, moves in it too.
      const waiting = new Map(queue.map((q) => [`${q.repo}#${q.pr}`, q.when]));
      for (const entry of own) {
        const when = waiting.get(entry.pr);
        if (when && !entry.row.running)
          entry.row = { ...entry.row, queue: { pr: entry.pr, when }, queuedPr: entry.pr, menu: entry.row.menu.includes("unqueue") ? entry.row.menu : [...entry.row.menu, "unqueue"] };
      }
      const shown = new Set(own.map(({ pr }) => pr));
      const queued = queue
        .filter((q) => !shown.has(`${q.repo}#${q.pr}`))
        .map(queuedRow)
        .filter(({ row }) => matches(f.query(), row.text));
      // The reviews that run, newest first, then those that wait, in the order they start; a row
      // the queue leaves out, such as a request a round has yet to take, after those, newest first.
      const rank = ({ pr, row }: { pr: string; row: Row }) => (row.running ? -1 : (place.get(pr) ?? queue.length));
      const rows = [...own, ...queued].sort((a, b) => rank(a) - rank(b) || b.at - a.at).map(({ row }) => row);
      return { id: group.id, title: group.title, dot: GROUP_DOTS[group.id] ?? "idle", rows, queued: rows.filter((row) => !row.running).length };
    });
  });
  const words = () => {
    const waiting = waitingCount(store);
    return waiting === 0 ? "Nothing waiting on you" : `${waiting} waiting on you`;
  };
  const summary = () => {
    const fromSpan = recent().length;
    const earlier = older().length;
    if (!f.older() || earlier === 0) return countWords(fromSpan, "review", store.state.span);
    const span = spanOf(store.state.span).words;
    return `${plural(fromSpan + earlier, "review")}: ${fromSpan} ${span} and ${earlier} older ${earlier === 1 ? "one that still waits" : "ones that still wait"} on you`;
  };
  return (
    <>
      <TabHeader store={store} title="Reviews" words={words()} />
      <div class="w-tab-body">
        <Loaded store={store}>
          <div class="w-toolbar">
            <SearchBox label="Search reviews" value={f.query()} onInput={f.setQuery} />
            <SpanMenu store={store} filters={f} />
          </div>
          <RequestReview store={store} />
          <RowList
            store={store}
            list="reviews"
            stackPanel={props.stackPanel}
            sections={sections()}
            view={f.reviews}
            summary={
              <>
                <span>{summary()}</span>
                <Show when={older().length > 0 && store.state.span !== "all"}>
                  <Show
                    when={f.older()}
                    fallback={
                      <>
                        <span>{` · ${older().length} older ${older().length === 1 ? "one still waits" : "ones still wait"} on you`}</span>
                        <button type="button" class="w-link" onClick={() => f.setOlder(true)}>
                          Show them
                        </button>
                      </>
                    }
                  >
                    <button type="button" class="w-link" onClick={() => f.setOlder(false)}>
                      Leave the older ones out
                    </button>
                  </Show>
                </Show>
              </>
            }
            empty={<Nothing store={store} filters={f} filtered={f.query() !== ""} noun="review" />}
          />
        </Loaded>
      </div>
    </>
  );
}

/**
 * The Past reviews tab at /past: the reviews of the span the user removed, newest first, in one
 * section, which a row's ⋯ menu or the section's link restores. It shows 10 rows at first, as Reviews
 * does. Like Reviews it has one row per pull request, its newest review: an earlier review of a pull
 * request a newer one replaced is no row, and opens from the newer review's version menu.
 */
export function PastTab(props: { store: PageStore; filters: ListFilters; stackPanel: StackPanelState }) {
  const store = props.store;
  const f = props.filters;
  const rowOf = (review: ListedReview): Row => {
    const title = review.title ?? `${review.repo ?? ""}#${review.pr}`;
    const author = review.author ? `@${review.author}` : null;
    const detail = [reviewedRef(review), author, shortDate(review.ended_at ?? review.started_at)]
      .filter(Boolean)
      .join(" · ");
    return {
      id: review.run_id,
      stack: review.stack,
      route: `/reviews/${review.run_id}`,
      title,
      detail,
      author: review.author,
      size: sizeWords(review),
      day: null,
      text: searchText(title, detail, review),
      // Rerun review reruns a removed PR's review too, which puts it back in the list.
      menu: !review.local && review.repo && review.outcome !== "running" && review.outcome !== "not_reviewed" ? ["restore", "retry"] : ["restore"],
      running: review.outcome === "running",
      provider: review.provider,
    };
  };
  // whooper-reviews gives no item to a review the user removed, and to no other.
  // As in Reviews, the sections track the list the store replaces whole, and the search.
  const sections = createMemo(() => {
    void [store.state.listed, f.pastQuery()];
    return untrack((): Section[] => [
      {
        id: "removed",
        title: "Removed",
        dot: "idle",
        rows: (store.state.listed?.reviews ?? [])
          .filter((review) => review.item === null && inSpan(store, review))
          .map(rowOf)
          .filter((row) => matches(f.pastQuery(), row.text)),
      },
    ]);
  });
  const total = () => sections().reduce((sum, section) => sum + section.rows.length, 0);
  return (
    <>
      <TabHeader store={store} title="Past reviews" words="Reviews you removed" />
      <div class="w-tab-body">
        <Loaded store={store}>
          <div class="w-toolbar">
            <SearchBox label="Search past reviews" value={f.pastQuery()} onInput={f.setPastQuery} />
            <SpanMenu store={store} filters={f} />
          </div>
          <RowList
            store={store}
            list="past"
            stackPanel={props.stackPanel}
            sections={sections()}
            view={f.past}
            summary={<span>{countWords(total(), "past review", store.state.span)}</span>}
            empty={<Nothing store={store} filters={f} filtered={f.pastQuery() !== ""} noun="past review" />}
          />
        </Loaded>
      </div>
    </>
  );
}

/** Its children once whooper-reviews answered for the span, else that it reads, or why a read failed. */
function Loaded(props: { store: PageStore; children: unknown }) {
  return (
    <Show
      when={props.store.state.listed}
      fallback={
        <Show when={props.store.state.loadError} fallback={<p class="w-empty" role="status">Reading reviews…</p>}>
          {(error) => (
            <p class="w-error" role="alert">
              {error()}
            </p>
          )}
        </Show>
      }
    >
      {props.children as never}
    </Show>
  );
}

/** The list's search box, which ⌘F (Ctrl+F elsewhere) focuses, its text selected, as the review's find bar opens. */
function SearchBox(props: { label: string; value: string; onInput: (value: string) => void }) {
  let input!: HTMLInputElement;
  onSettled(() => {
    const keys = (event: KeyboardEvent) => {
      if (!findKey(event) || event.shiftKey || event.key.toLowerCase() !== "f") return;
      event.preventDefault();
      input.focus();
      input.select();
    };
    document.addEventListener("keydown", keys, true);
    return () => document.removeEventListener("keydown", keys, true);
  });
  return (
    <label class="w-search">
      <SearchIcon />
      <input
        ref={(element: HTMLInputElement) => (input = element)}
        class="pt-input"
        type="search"
        aria-label={props.label}
        placeholder="Title, repo, PR number, or author"
        value={props.value}
        onInput={(e) => props.onInput(e.currentTarget.value)}
      />
    </label>
  );
}

/** The menu that picks how far back both lists go, which a click opens: Today, Last 7 days, Last 30 days, or All time. */
function SpanMenu(props: { store: PageStore; filters: ListFilters }) {
  return (
    <Menu
      label="How far back the lists go"
      text={spanOf(props.store.state.span).label}
      items={SPANS.map((span) => ({ value: span.value, label: span.label, type: "radio" as const, checked: span.value === props.store.state.span }))}
      onSelect={(value) => {
        props.store.setSpan(value as Span);
        props.filters.restart();
      }}
    />
  );
}

/** Why each of an action's calls on rows that failed failed, by outcomes in the same order: one
 * review's failure in the command's own words, several's a line each, "“Title”: why"; undefined when
 * none failed. */
export function failedWords(rows: Named[], outcomes: Outcome[]): string | undefined {
  const failed = rows.filter((_, i) => outcomes[i].error !== undefined);
  if (failed.length === 0) return undefined;
  if (rows.length === 1) return outcomes[0].error;
  return failed.map((r) => `${quoted(r.title)}: ${outcomes[rows.indexOf(r)].error}`).join("\n");
}

/** What a bulk action left alone, and why: "Left “Title” alone: still running." */
export function leftWords(action: RowAction, left: Named[]): string {
  const what = (rows: Named[]) => (rows.length === 1 ? quoted(rows[0].title) : `${rows.length} reviews`);
  const running = left.filter((row) => row.running);
  const other = left.filter((row) => !row.running);
  return [
    running.length > 0 ? `Left ${what(running)} alone: still running.` : "",
    other.length > 0 ? `Left ${what(other)} alone: ${ACTIONS[action].label} doesn't apply.` : "",
  ]
    .filter(Boolean)
    .join(" ");
}

/**
 * A list's sections, in the order given, leaving out each with no rows. Each has a header: a checkbox
 * that selects every review of the section an action fits, those past the rows shown among them; the
 * section's dot, name, and count, which a click folds or unfolds; the section's LINKED action as a link
 * that runs on all of its reviews it fits, "Rerun all 4" or "Park 2 of 3", asking first when that is
 * more than one, since one click runs it and Rerun has no Undo; and a ⋯ menu with each other action
 * that fits at least one of its reviews, which runs on all it fits, "Remove 2 of 5 from the list". Each
 * section shows its first 10 rows, then Show 50 more, which shows the next 50, or as many as are left,
 * "Show 4 more", until all show, and Show all while more than 50 are left. Above the sections, one line
 * says how many reviews the list has, `summary`, and under it, the moment an action is pressed, what
 * it is doing, "Queuing 4 reruns…", while the rows it runs on say so in their detail line and every
 * action control waits, then what it did, with Undo for a park or a removal, and why any of it failed. The line and those stay in view while the list
 * scrolls, so they show wherever in the list the action ran.
 *
 * The reviews of one stack of pull requests show, in each section, as one group of the stack's
 * reviews of that status, in the place of the section's newest one (see groupStacks): a header with
 * a chevron that folds the group, "Stack · 2 of 4 PRs · main", which a click opens the stack's panel
 * with (see StackPanel), and where the stack's other reviews are, "1
 * more in Needs a look, 1 in Review failed", each part a link that opens and focuses that section's
 * group of the stack; a checkbox that selects the group's reviews an action fits; and a ⋯ menu with
 * each action that fits at least one of them, "Rerun all 2", and Select whole stack, which selects the
 * stack's reviews in every section; then the group's rows, bottom first, each saying its place in the
 * stack, "2 of 4". j and k stop at a group's header, then at each of its rows while it is open; x on
 * the header selects the group and Enter opens the stack's panel.
 *
 * The line also says what the last approval is doing and did, which the store keeps across the
 * review it came from, until the list's own next action. The list opens scrolled where it was; after
 * an approval's return the focus is on the row after the approved one, or before it for the last.
 *
 * j and k select the next and previous row shown, across the sections, from the first or the last
 * and around, and move the focus to it, as they step through the walkthrough's places; Enter opens
 * it, also once the focus left the rows for the page itself, as after Back to the list. Not while
 * typing, with a modifier, or while a menu or dialog is open, where Escape closes it.
 *
 * Each row an action fits shows a checkbox, which a click checks or unchecks without opening the
 * review, so rows of several sections can be checked at once: x checks or unchecks the selected row,
 * Shift and a click checks or unchecks every row of its section from the last one checked or unchecked
 * there, a row's ⋯ menu has Select, ⌘A checks every row shown, and Escape unchecks them all. The line
 * then says how many are checked and in how many sections, "7 selected in 3 sections", and offers
 * each action that fits at least one of them, with how many it fits, "Rerun 5 of 7". An action runs
 * with one call on the reviews it fits, says what it did and which reviews it left alone and why, and
 * the ones whose call failed beside why; Remove on more than one asks first, with how many. The
 * reviews it worked on leave the selection; the ones whose call failed, or that it left alone, keep
 * theirs. The line counts and acts on only the checked rows the search and span find; a checked row
 * the search hides stays checked, unseen, until Escape or Clear.
 *
 * In Reviewing, a line, "Queued · they start in this order as the running reviews finish", comes
 * before the reviews that wait, and each one outside a stack's group moves in the queue among those of
 * its round, and a later round's up into the running round's: by a drag of its handle, by Alt+↑ and
 * Alt+↓, or by Move to top, up, and down in its ⋯ menu. The list shows the move at once
 * (PageStore.moveQueued); a move that fails puts the row back, and a line under the list's says
 * "Failed:" and why, or, when Whooper held a later round's review out of the running round, its row
 * says "Can't start this round:" and why. The reviews that run don't move in the queue.
 *
 * A row also drags to another section, by the same handle, which each row that can move has: Parked
 * parks it, Reviewing's queue reruns it, Done marks it done, and Ready to approve or Needs a look
 * unparks it or takes it off the queue (MOVES). While it drags, the sections it can go to show, the
 * empty ones too, and the one under the pointer has a line around it; a section it can't go to shows
 * none. Letting go runs the action as its ⋯ menu would, and the line says where the row landed,
 * "Moved #12 back to Needs a look", with Undo for a park or a mark as done. Escape leaves it. The
 * keyboard moves a row by the same actions in its ⋯ menu.
 */
function RowList(props: {
  store: PageStore;
  list: StackList;
  stackPanel: StackPanelState;
  sections: Section[];
  view: ListView;
  summary: JSX.Element;
  empty: JSX.Element;
}) {
  const store = props.store;
  const view = props.view;
  let body: HTMLDivElement | undefined;
  /** The button j and k focus for a stop: a row's, or a stack group's header's, whose stop is its groupKey. */
  const buttonOf = (id: string) =>
    body?.querySelector<HTMLButtonElement>(
      id.startsWith("stack:") ? `[data-group="${CSS.escape(id)}"] .w-stack-open` : `[data-row="${CSS.escape(id)}"] .w-row-open`,
    ) ?? null;
  // The sections a drag can drop its row on, which show while it drags, the empty ones too.
  const [targets, setTargets] = createSignal<ReadonlySet<string>>(new Set());
  const sections = createMemo(() => {
    const listed = store.state.listed;
    return groupStacks(
      props.sections.filter((section) => section.rows.length > 0 || targets().has(section.id)),
      (id) => (listed ? wholeStack(listed, props.list, id) : null),
    );
  });
  /** A stack group's key in the view's folds and as a stop of j and k: stack:<section>:<stack id>. */
  const groupKey = (group: StackGroup) => `stack:${group.section}:${group.id}`;
  const groupOpen = (group: StackGroup) => !view.folded(groupKey(group));
  /** The entries section shows: none while folded, else its first limit, a stack's group counting as one. */
  const entriesIn = (section: ShownSection) => (view.folded(section.id) ? [] : section.entries.slice(0, view.limit(section.id)));
  /** The rows section shows, in order, an open group's among them. */
  const shownIn = (section: ShownSection) => entriesIn(section).flatMap((entry) => (entry.row ? [entry.row] : groupOpen(entry.group) ? entry.group.rows : []));
  const shown = createMemo(() => sections().flatMap(shownIn));
  /** What j and k step through, in order: each row shown, and each stack group's header before its rows. */
  const stops = createMemo(() =>
    sections().flatMap((section) =>
      entriesIn(section).flatMap((entry): { id: string; row?: Row; group?: StackGroup }[] =>
        entry.row
          ? [{ id: entry.row.id, row: entry.row }]
          : [{ id: groupKey(entry.group), group: entry.group }, ...(groupOpen(entry.group) ? entry.group.rows.map((row) => ({ id: row.id, row })) : [])],
      ),
    ),
  );
  const selectable = (row: Row) => row.menu.length > 0;
  /** Opens a row: its review, or for a queued request without one, its PR on GitHub. */
  const openRow = (row: Row) => (row.url ? void store.openUrl(row.url).catch(() => undefined) : store.open(row.route));

  const { checked, setChecked } = view;
  // The row last checked or unchecked, where a Shift-click's range starts.
  let anchor: string | null = null;
  const checkedRows = createMemo(() => sections().flatMap((section) => section.rows.filter((row) => checked().has(row.id))));
  const checkedSections = createMemo(() => sections().filter((section) => section.rows.some((row) => checked().has(row.id))));
  const fitting = (rows: Row[], action: RowAction) => rows.filter((row) => row.menu.includes(action));
  /** The actions that fit at least one of rows, in the order the menus list them. */
  const actionsFor = (rows: Row[]) => ORDER.filter((action) => rows.some((row) => row.menu.includes(action)));
  const everyOf = (all: Row[]) => {
    const rows = all.filter(selectable);
    return rows.length > 0 && rows.every((row) => checked().has(row.id));
  };
  const someOf = (rows: Row[]) => rows.some((row) => checked().has(row.id));

  function setMany(ids: readonly string[], on: boolean) {
    const next = new Set(checked());
    for (const id of ids) {
      if (on) next.add(id);
      else next.delete(id);
    }
    setChecked(next);
  }

  /** Checks or unchecks row, or with range every row of its section shown from the anchor to it, and
   * selects it. */
  function check(row: Row, on: boolean, range: boolean) {
    const section = sections().find((s) => shownIn(s).some((r) => r.id === row.id));
    const rows = section ? shownIn(section).filter(selectable) : [];
    const to = rows.findIndex((r) => r.id === row.id);
    const from = range && anchor !== null ? rows.findIndex((r) => r.id === anchor) : -1;
    setMany(from < 0 || to < 0 ? [row.id] : rows.slice(Math.min(from, to), Math.max(from, to) + 1).map((r) => r.id), on);
    anchor = row.id;
    view.setSelected(row.id);
  }

  /** Checks every review of section an action fits, those not shown among them, or unchecks them all
   * once each is checked. */
  function checkSection(section: Section) {
    setMany(section.rows.filter(selectable).map((row) => row.id), !everyOf(section.rows));
    anchor = null;
  }

  /** Checks every review of a stack's group an action fits, or unchecks them all once each is
   * checked, and selects its header. */
  function checkGroup(group: StackGroup) {
    setMany(group.rows.filter(selectable).map((row) => row.id), !everyOf(group.rows));
    anchor = null;
    view.setSelected(groupKey(group));
  }

  /** Checks every review of the stack an action fits, in each section, those not shown among them. */
  function checkWholeStack(id: string) {
    const rows = sections().flatMap((section) => section.rows.filter((row) => row.stack?.id === id && selectable(row)));
    setMany(rows.map((row) => row.id), true);
    anchor = null;
  }

  /** Opens the section's group of the stack, past the rows the section shows if need be, then selects
   * and focuses its header. */
  function jump(id: string, to: string) {
    const section = sections().find((s) => s.id === to);
    const at = section ? section.entries.findIndex((entry) => entry.group?.id === id) : -1;
    if (!section || at < 0) return;
    const key = groupKey(section.entries[at].group!);
    view.setFolded(to, false);
    if (at >= view.limit(to)) view.setLimit(to, at + 1);
    view.setFolded(key, false);
    view.setSelected(key);
    // The header to focus draws only at the next flush.
    flush();
    const button = buttonOf(key);
    button?.focus();
    button?.scrollIntoView?.({ block: "nearest" });
  }

  function clear() {
    setChecked(new Set<string>());
    anchor = null;
  }

  // The list opens scrolled where it was, and after an approval's return, with the focus on the row
  // after the approved one's, or before it for the last, so the keyboard carries on down the list.
  let top: HTMLDivElement | undefined;
  onSettled(() => {
    const scroller = top?.closest<HTMLElement>(".w-tab-body");
    if (!scroller) return;
    scroller.scrollTop = view.scrolled();
    const keep = () => view.setScrolled(scroller.scrollTop);
    scroller.addEventListener("scroll", keep, { passive: true });
    return () => scroller.removeEventListener("scroll", keep);
  });
  onSettled(() => {
    const from = store.takeReturned();
    if (from === null) return;
    const rows = untrack(shown);
    const at = rows.findIndex((row) => row.id === from);
    const next = at < 0 ? rows.find((row) => row.id === untrack(view.selected)) : (rows[at + 1] ?? rows[at - 1]);
    if (!next) return;
    view.setSelected(next.id);
    const button = buttonOf(next.id);
    button?.focus({ preventScroll: true });
    button?.scrollIntoView?.({ block: "nearest" });
  });
  onSettled(() => {
    const keys = (event: KeyboardEvent) => {
      if (event.defaultPrevented || typing(event, { checkbox: true }) || event.altKey) return;
      const all = (event.metaKey || event.ctrlKey) && !event.shiftKey && event.key.toLowerCase() === "a";
      if (!all && (event.metaKey || event.ctrlKey)) return;
      if (!all && !["j", "k", "Enter", "x", "Escape"].includes(event.key)) return;
      if (overlayOpen()) return;
      const rows = untrack(stops);
      const now = rows.findIndex((stop) => stop.id === untrack(view.selected));
      const at = rows[now];
      if (all) {
        event.preventDefault();
        setMany(untrack(shown).filter(selectable).map((row) => row.id), true);
        anchor = null;
        return;
      }
      if (event.key === "Escape") {
        if (untrack(checked).size === 0) return;
        event.preventDefault();
        clear();
        return;
      }
      if (event.key === "x") {
        if (at?.group) {
          event.preventDefault();
          checkGroup(at.group);
          return;
        }
        if (!at?.row || !selectable(at.row)) return;
        event.preventDefault();
        check(at.row, !untrack(checked).has(at.row.id), false);
        return;
      }
      if (event.key === "Enter") {
        // A focused button, a selected row's, a stack group's, or a section's header among them, takes
        // Enter itself.
        if (!at || (document.activeElement && document.activeElement !== document.body)) return;
        event.preventDefault();
        if (at.row) openRow(at.row);
        else if (at.group) props.stackPanel.open(props.list, at.group.id, buttonOf(at.id));
        return;
      }
      if (rows.length === 0) return;
      event.preventDefault();
      const by = event.key === "j" ? 1 : -1;
      const next = rows[now < 0 ? (by > 0 ? 0 : rows.length - 1) : (now + by + rows.length) % rows.length];
      view.setSelected(next.id);
      const button = buttonOf(next.id);
      button?.focus();
      button?.scrollIntoView?.({ block: "nearest" });
    };
    document.addEventListener("keydown", keys);
    return () => document.removeEventListener("keydown", keys);
  });
  // The list's line under the count: what the last action is doing, then what it did, with Undo for
  // a park or a removal, and why any of it failed. The rows it runs on say so in their detail line.
  const feedback = createFeedback();
  const [acting, setActing] = createSignal<{ ids: ReadonlySet<string>; words: string } | null>(null);
  // A running review's progress counts on by the second while the list stays open (progressWords).
  const [clock, setClock] = createSignal(Date.now());
  const ticking = setInterval(() => setClock(Date.now()), PROGRESS_TICK_MS);
  onCleanup(() => clearInterval(ticking));
  /** Whether the action controls are disabled: while an action runs, and the store's hold after it. */
  const busy = () => store.held() || feedback.pending();
  // Rewrite places takes minutes, so it has a line of its own and leaves the other actions free while
  // it runs; only another rewrite waits for it.
  const rewrites = createFeedback();
  const [rewriting, setRewriting] = createSignal<ReadonlySet<string>>(new Set());
  /** Whether action's controls are disabled. */
  const blocked = (action: RowAction) => busy() || (action === "rewrite" && rewrites.pending());
  // The action that waits for the user to confirm it: the rows it runs on, and the rows it leaves alone.
  const [confirming, setConfirming] = createSignal<{ action: RowAction; rows: Row[]; left: Row[] } | null>(null);

  /** Runs action on rows, in as few calls as Prompting Time's limits allow: says at once that it runs,
   * and how far it got while more calls follow, then what it did, with Undo for a
   * park or a removal, which rows of `left` it did not run on and why, and which calls failed and why;
   * the rows it worked on leave the selection; `said`, read once the lists are read again, words what
   * it did in place of the action's own words, as a drag says where its row landed. Runs nothing while
   * another action runs or is held. */
  async function apply(rows: Row[], action: RowAction, left: Row[] = [], said?: () => string | undefined) {
    if (action === "rewrite") return rewrite(rows, left);
    if (store.heldNow() || feedback.busy()) return;
    const { command, flags, done, undo, pending, row } = ACTIONS[action];
    // The list's own action takes its line from an approval's word.
    store.clearNotice();
    setActing({ ids: new Set(rows.map((r) => r.id)), words: row });
    // The selection when the action was pressed: a row checked while the call and the lists' read
    // after it run stays checked.
    const before = checked();
    const words = pending(whatOf(rows), rows.length);
    await feedback.run(words, async () => {
      let outcomes: Outcome[];
      // A section's action on more reviews than one call takes says how far it got, such as "32 of 82 done".
      const progress = (done: number, total: number) => feedback.progress(`${words} ${done} of ${total} done`);
      try {
        outcomes =
          rows.length > 0
            ? await store.actOn(
                command as Exclude<typeof command, "rewrite-places">,
                rows.map((r) => (action === "unqueue" ? r.queuedPr! : (r.runId ?? r.id))),
                flags,
                progress,
              )
            : [];
      } finally {
        // Once the call returns, or throws, no row says it runs: each says what Whooper now lists,
        // such as "Rerun starting…".
        setActing(null);
      }
      const worked = rows.filter((_, i) => outcomes[i].error === undefined);
      // The rows it worked on leave the selection, as its line says what it did.
      const ids = new Set(worked.map((r) => r.id));
      setChecked(new Set([...checked()].filter((id) => !(ids.has(id) && before.has(id)))));
      anchor = null;
      const did = worked.length > 0 ? (said?.() ?? done(whatOf(worked), outcomes.filter((outcome) => outcome.error === undefined))) : "";
      return {
        text: [did, leftWords(action, left)].filter(Boolean).join(" "),
        follow: undo && worked.length > 0 ? { label: "Undo", run: () => void apply(worked, undo) } : undefined,
        failed: failedWords(rows, outcomes),
      };
    });
  }

  /** Rewrites the places of rows on its own line, as apply runs the other actions, while they stay free. */
  async function rewrite(rows: Row[], left: Row[]) {
    if (store.heldNow() || rewrites.busy()) return;
    const { done, pending } = ACTIONS.rewrite;
    const before = checked();
    setRewriting(new Set(rows.map((r) => r.id)));
    await rewrites.run(pending(whatOf(rows), rows.length), async () => {
      let outcomes: Outcome[];
      try {
        outcomes = rows.length > 0 ? await store.rewriteAll(rows.map((r) => r.id)) : [];
      } finally {
        setRewriting(new Set<string>());
      }
      const worked = rows.filter((_, i) => outcomes[i].error === undefined);
      const ids = new Set(worked.map((r) => r.id));
      setChecked(new Set([...checked()].filter((id) => !(ids.has(id) && before.has(id)))));
      return {
        text: [worked.length > 0 ? done(whatOf(worked), outcomes) : "", leftWords("rewrite", left)].filter(Boolean).join(" "),
        failed: failedWords(rows, outcomes),
      };
    });
  }

  /** Runs action on the rows it fits, the checked rows', a section's, or a row's. When it fits more than
   * one, it asks first for a removal and for Review anyway, which starts full reviews, and for any
   * action with `ask`, as a section's link passes. */
  async function run(action: RowAction, rows: Row[], ask = false) {
    if (store.heldNow() || (action === "rewrite" ? rewrites.busy() : feedback.busy())) return;
    const fit = fitting(rows, action);
    const left = rows.filter((row) => !row.menu.includes(action));
    if (fit.length > 1 && (ask || action === "remove" || action === "anyway" || action === "unqueue")) setConfirming({ action, rows: fit, left });
    else await apply(fit, action, left);
  }

  /** A row's detail line's parts, with its PR's size and file count, the day it started before today,
   * and what an action does to it now; without its "@author" when its stack's group header names the
   * author (byline). */
  const detailOf = (row: Row, byline = false) => {
    const now = acting();
    const said = row.progress ? row.detail.replace(row.progress.words, progressWords(row.progress.value, clock())) : row.detail;
    const detail = said.split(" · ").filter((part) => !(byline && row.author && part === `@${row.author}`));
    return [...detail, ...(row.size?.split(" · ") ?? []), row.day, now?.ids.has(row.id) ? now.words : null, rewriting().has(row.id) ? ACTIONS.rewrite.row : null].filter(Boolean);
  };

  const selectedWords = () => {
    const among = checkedSections();
    return `${checkedRows().length} selected in ${among.length === 1 ? among[0].title : `${among.length} sections`}`;
  };
  const selectAllWords = (section: Section) => {
    const count = section.rows.filter(selectable).length;
    return count === 1 ? `Select the review in ${section.title}` : `Select all ${count} in ${section.title}`;
  };
  /** The action section's header shows as a link, when it fits at least one of the section's reviews. */
  const linkOf = (section: Section): RowAction | undefined => actionsFor(section.rows).find((action) => action === LINKED[section.id]);
  const sectionLabel = (section: Section, action: RowAction) =>
    countedLabel(action, fitting(section.rows, action).length, section.rows.length);
  const sectionItems = (section: Section): MenuItem[] =>
    actionsFor(section.rows)
      .filter((action) => action !== linkOf(section))
      .map((action) => ({ value: action, label: sectionLabel(section, action), disabled: blocked(action) }));
  /** The moves a row's ⋯ menu offers in the queue, where it can go (spotsOf): Move to top, Move up,
   * and Move down, with the keys that do the same. A row of a later round moves up into the running
   * round's queue. */
  const moveItems = (section: ShownSection | undefined, row: Row): MenuItem[] => {
    if (!section || !row.queue) return [];
    const { spots, at } = spotsOf(section, row);
    if (at < 0) return [];
    return [
      ...(spots[0]?.to ? [{ value: "top", label: "Move to top" }] : []),
      ...(spots[at - 1]?.to ? [{ value: "up", label: "Move up", description: "⌥↑" }] : []),
      ...(spots[at + 2]?.to ? [{ value: "down", label: "Move down", description: "⌥↓" }] : []),
    ];
  };
  const menuItems = (row: Row, section?: ShownSection): MenuItem[] => [
    { value: "open", label: "Open" },
    ...(selectable(row) ? [{ value: "select", label: "Select" }] : []),
    ...moveItems(section, row),
    ...row.menu.map((action) => ({ value: action, label: ACTIONS[action].label, disabled: blocked(action) })),
  ];
  const onMenu = (row: Row, value: string, section?: ShownSection) => {
    if (value === "open") openRow(row);
    else if (value === "select") check(row, true, false);
    else if (section && (value === "top" || value === "up" || value === "down")) {
      const { spots, at } = spotsOf(section, row);
      void moveTo(row, spots[value === "top" ? 0 : value === "up" ? at - 1 : at + 2]);
    } else void run(value as RowAction, [row]);
  };

  /** One entry of Reviewing that waits in the queue, as a move names it: its key in the list, a row's
   * id or a stack group's key; its first PR and its last, which differ for a group; and its round
   * (QueuedReview's when). A row out of any stack's group moves; a group only takes rows moved before
   * or after it, so its PRs stay together, bottom first. */
  type Waiting = { key: string; pr: string; last: string; when: string };
  const waitingIn = (section: ShownSection): Waiting[] =>
    section.entries.flatMap((entry): Waiting[] => {
      if (entry.row) return entry.row.queue ? [{ key: entry.row.id, ...entry.row.queue, last: entry.row.queue.pr }] : [];
      const rows = section.rows.filter((row) => row.stack?.id === entry.group.id && row.queue);
      const [first, last] = [rows[0]?.queue, rows[rows.length - 1]?.queue];
      return first && last ? [{ key: groupKey(entry.group), ...first, last: last.pr }] : [];
    });
  /**
   * A place a move can put a row that waits, in the list's order: where it goes in Whooper's queue
   * (QueueTo), none for the two places beside the row, where it stays; the drop line a drag shows
   * there; and the entry and edge the line sits on, which a drag measures the pointer against.
   */
  type Spot = { to?: QueueTo; line: { key: string; side: "before" | "after" } };
  /**
   * Where row can go, and where it is (at, the spot just before it): before each entry of its round,
   * then after the round's last. A row of a later round can also go into the running round's queue,
   * which comes first: before each entry the running round holds, then after the last. A row of the
   * running round has no spot in a later round: Whooper keeps it in the round that holds it.
   */
  const spotsOf = (section: ShownSection, row: Row): { spots: Spot[]; at: number } => {
    const all = waitingIn(section);
    const when = row.queue?.when;
    const round = all.filter((w) => w.when === when);
    const ahead = when === "this-round" ? [] : all.filter((w) => w.when === "this-round");
    const own = round.findIndex((w) => w.key === row.id);
    if (own < 0) return { spots: [], at: -1 };
    const spots: Spot[] = ahead.map((w) => ({ to: { before: w.pr }, line: { key: w.key, side: "before" } }));
    if (ahead.length > 0) spots.push({ to: { after: ahead[ahead.length - 1].last }, line: { key: ahead[ahead.length - 1].key, side: "after" } });
    const base = spots.length;
    const last = round[round.length - 1];
    round.forEach((w, i) => spots.push({ to: i === own || i === own + 1 ? undefined : { before: w.pr }, line: { key: w.key, side: "before" } }));
    const next = all[all.indexOf(last) + 1];
    spots.push({ to: own === round.length - 1 ? undefined : { before: next?.pr ?? null }, line: { key: last.key, side: "after" } });
    return { spots, at: base + own };
  };
  // Why the last move in the queue failed, under the list's line, until the next move.
  const [moveLine, setMoveLine] = createSignal<Line | null>(null);
  // Why Whooper kept the row of a later round out of the running round, on that row, until the next move.
  const [refused, setRefused] = createSignal<{ id: string; why: string } | null>(null);
  /** Moves row to spot: at once in the list, with the focus kept where it was and the row selected,
   * then in Whooper's queue. A failure puts it back; when Whooper held a later round's review out of
   * the running round, the row says why, "Can't start this round: Whooper is paused", and otherwise a
   * line under the list's does. */
  async function moveTo(row: Row, spot: Spot | undefined) {
    if (!spot?.to || !row.queue) return;
    setMoveLine(null);
    setRefused(null);
    const focused = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const moved = store.moveQueued(row.queue.pr, spot.to);
    view.setSelected(row.id);
    // The row's element moved, which takes the focus off it in WebKit and Chrome.
    flush();
    if (focused?.isConnected && document.activeElement !== focused) focused.focus({ preventScroll: true });
    body?.querySelector(`[data-row="${CSS.escape(row.id)}"]`)?.scrollIntoView?.({ block: "nearest" });
    try {
      await moved;
    } catch (e) {
      const held = /can't start this round: (.+)$/s.exec(message(e));
      if (held) setRefused({ id: row.id, why: `Can't start this round: ${held[1].trim()}` });
      else setMoveLine({ failed: `${quoted(row.title)} stays where it was: ${message(e)}` });
    }
  }
  /** Alt+↑ and Alt+↓ on a row that waits in the queue move it up or down one place (spotsOf); up from
   * the top of a later round goes to the end of the running round's queue. */
  function moveKey(event: KeyboardEvent, section: ShownSection | undefined, row: Row) {
    if (!section || !row.queue || !event.altKey || event.metaKey || event.ctrlKey || event.shiftKey) return;
    if (event.key !== "ArrowUp" && event.key !== "ArrowDown") return;
    event.preventDefault();
    const { spots, at } = spotsOf(section, row);
    void moveTo(row, spots[event.key === "ArrowUp" ? at - 1 : at + 2]);
  }
  // The row a drag moves, and where the drop line shows: before or after an entry, by its key, or
  // around a section the row moves to, by section:<id>.
  const [dragging, setDragging] = createSignal<string | null>(null);
  const [drop, setDrop] = createSignal<{ key: string; side: "before" | "after" | "into" } | null>(null);
  const dropOn = (key: string) => (drop()?.key === key ? drop()!.side : undefined);
  /** The action a drag of row, in section from, onto section to runs (MOVES), when its ⋯ menu offers it. */
  const moveOf = (row: Row, from: string, to: string): RowAction | undefined => {
    const at = from === "reviewing" ? (row.running ? "running" : "queued") : from === "parked" && row.id.startsWith("request:") ? "parked request" : from;
    const action = MOVES[at]?.[to];
    return action && row.menu.includes(action) ? action : undefined;
  };
  /** The sections of the list row, in section from, can move to. */
  const movesOf = (row: Row, from: string) => props.sections.filter((section) => section.id !== from && moveOf(row, from, section.id)).map((section) => section.id);
  /** Where a drag left a review, once the lists are read again: "Moved #12 back to Needs a look", or
   * undefined when its PR has no review in the list, as a request taken off the queue. */
  const landedWords = (row: Row, action: RowAction) => {
    const review = store.state.listed?.reviews.find((r) => r.item && `${r.repo}#${r.pr}` === row.pr);
    const title = GROUPS.find((group) => group.id === review?.item?.group)?.title;
    return title && `Moved #${review!.pr} ${action === "unpark" || action === "unqueue" ? "back " : ""}to ${title}.`;
  };
  /**
   * Drags row, of section from, by its handle, with pointer events, which WebKit in Prompting Time
   * delivers to a page in its sandbox where HTML drag and drop is unreliable. The sections it can move
   * to (movesOf) show, empty or not; over one, a line goes around it, and letting go runs the move's
   * action (MOVES), with what apply says and the Undo it offers, where the row landed in place of the
   * action's words. Elsewhere, a row that waits in the queue shows a line at the spot (spotsOf) nearest
   * the pointer, each spot at the top or bottom edge of its entry, and letting go moves it there.
   * Escape or a cancelled pointer leaves it.
   */
  function startDrag(event: PointerEvent, from: string, row: Row) {
    const section = sections().find((s) => s.id === from);
    // While an action runs or holds the buttons, a row moves to no other section, as its menu is held.
    const into = store.heldNow() || feedback.busy() ? [] : movesOf(row, from);
    if (event.button !== 0 || !section || (!row.queue && into.length === 0)) return;
    event.preventDefault();
    const { spots } = row.queue ? spotsOf(section, row) : { spots: [] };
    const elementOf = (key: string) =>
      body?.querySelector<HTMLElement>(key.startsWith("stack:") ? `[data-group="${CSS.escape(key)}"]` : `[data-row="${CSS.escape(key)}"]`);
    const placed = spots.flatMap((spot) => {
      const element = elementOf(spot.line.key);
      return element ? [{ spot, element }] : [];
    });
    let chosen: Spot | string | undefined;
    setTargets(new Set(into));
    setDragging(row.id);
    const move = (e: PointerEvent) => {
      // The sections show from the drag's start on, so each move measures them where they are now.
      const over = [...(body?.querySelectorAll<HTMLElement>("[data-section]") ?? [])].find((element) => {
        const box = element.getBoundingClientRect();
        return e.clientY >= box.top && e.clientY < box.bottom;
      })?.dataset.section;
      chosen = over && into.includes(over) ? over : undefined;
      setDrop(chosen ? { key: `section:${over}`, side: "into" } : null);
      // Over another section, the row moves there or nowhere; it reorders only in its own.
      if (over && over !== from) return;
      let nearest = Infinity;
      for (const { spot, element } of placed) {
        const box = element.getBoundingClientRect();
        const distance = Math.abs((spot.line.side === "before" ? box.top : box.bottom) - e.clientY);
        if (distance < nearest) [nearest, chosen] = [distance, spot];
      }
      setDrop(typeof chosen === "object" && chosen.to ? chosen.line : null);
    };
    const end = (commit: boolean) => {
      document.removeEventListener("pointermove", move);
      document.removeEventListener("pointerup", up);
      document.removeEventListener("pointercancel", cancel);
      document.removeEventListener("keydown", escape, true);
      setDragging(null);
      setDrop(null);
      setTargets(new Set<string>());
      if (!commit) return;
      if (typeof chosen === "object") void moveTo(row, chosen);
      const action = typeof chosen === "string" && moveOf(row, from, chosen);
      if (action) void apply([row], action, [], () => landedWords(row, action));
    };
    const up = () => end(true);
    const cancel = () => end(false);
    const escape = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.preventDefault();
      e.stopPropagation();
      end(false);
    };
    document.addEventListener("pointermove", move);
    document.addEventListener("pointerup", up);
    document.addEventListener("pointercancel", cancel);
    document.addEventListener("keydown", escape, true);
    (event.currentTarget as HTMLElement).setPointerCapture?.(event.pointerId);
  }
  /** The key of section's first entry that waits to start, which the Queued line goes before: the first
   * after the reviews that run. */
  const firstQueued = (section: ShownSection) => {
    if (section.id !== "reviewing" || !section.queued) return undefined;
    const entry = section.entries.find((e) => (e.row ? !e.row.running : !e.group.rows.some((row) => row.running)));
    return entry ? (entry.row ? entry.row.id : groupKey(entry.group)) : undefined;
  };

  /** One review's row: its checkbox, its title and detail line, which open it, and its ⋯ menu. In a
   * stack's group, the line starts with its place in the stack, "2 of 4", and leaves out the author
   * when the group's header names it (byline). A row that waits in
   * Reviewing's queue, outside any stack's group (section given), also has a handle that drags it to
   * another place in its round, and Alt+↑ and Alt+↓ move it. A row that can move to another section of
   * the list, from its own (from), has the handle too, which drags it there. */
  const RowItem = (p: { row: Row; from: string; place?: string; byline?: boolean; section?: ShownSection }) => (
    <li
      class="w-row"
      data-row={p.row.id}
      data-selected={view.selected() === p.row.id ? "" : undefined}
      data-drop={dropOn(p.row.id)}
      data-dragging={dragging() === p.row.id ? "" : undefined}
      onKeyDown={(e) => moveKey(e, p.section, p.row)}
    >
      <input
        type="checkbox"
        class="w-row-check"
        aria-label={`Select ${p.row.title}`}
        disabled={!selectable(p.row)}
        checked={checked().has(p.row.id)}
        onFocus={() => view.setSelected(p.row.id)}
        onClick={(e) => check(p.row, e.currentTarget.checked, e.shiftKey)}
      />
      <button type="button" class="w-row-open" onFocus={() => view.setSelected(p.row.id)} onClick={() => openRow(p.row)}>
        <span class="w-row-title">{p.row.title}</span>
        <Show
          when={refused()?.id === p.row.id && refused()}
          fallback={<Details class="w-row-detail" mark={p.row.provider ? providerName(p.row.provider) : null} parts={[p.place, ...detailOf(p.row, p.byline)]} />}
        >
          {(said) => (
            <span class="w-row-detail" data-refused="">
              {said().why}
            </span>
          )}
        </Show>
      </button>
      {/* A handle that only moves the row to another section is the pointer's alone: the keyboard and
          a screen reader move it by the same actions in its ⋯ menu. */}
      <Show when={(p.section && p.row.queue) || movesOf(p.row, p.from).length > 0}>
        <button
          type="button"
          class="pt-icon-button w-drag"
          aria-label={p.section && p.row.queue ? `Reorder ${p.row.title}` : undefined}
          aria-hidden={p.section && p.row.queue ? undefined : "true"}
          tabindex={p.section && p.row.queue ? undefined : -1}
          aria-keyshortcuts={p.section && p.row.queue ? "Alt+ArrowUp Alt+ArrowDown" : undefined}
          onFocus={() => view.setSelected(p.row.id)}
          onPointerDown={(e) => startDrag(e, p.from, p.row)}
        >
          <GripIcon />
        </button>
      </Show>
      <Menu
        label={`Actions for ${p.row.title}`}
        icon={<EllipsisIcon />}
        items={menuItems(p.row, p.section)}
        onSelect={(value) => onMenu(p.row, value, p.section)}
      />
    </li>
  );

  /** Where a group's stack has its other PRs, as the group's header says it: each other section
   * that holds some, which `to` names for the link to its group, "1 more in Needs a look", "2 in
   * Reviewing"; how many the other list holds, "8 in Past reviews"; how many nobody reviewed,
   * "12 not reviewed", which opens the stack's panel (`panel`); then how many of the list's PRs the
   * search or the span leaves out, "1 not shown". */
  const elsewhereOf = (group: StackGroup): { words: string; to?: string; panel?: boolean }[] => [
    ...group.others.map((other, i) => ({ words: `${other.count}${i === 0 ? " more" : ""} in ${other.title}`, to: other.section })),
    ...(group.elsewhere > 0 ? [{ words: `${group.elsewhere} in ${props.list === "past" ? "Reviews" : "Past reviews"}` }] : []),
    ...(group.unreviewed > 0 ? [{ words: `${group.unreviewed} not reviewed`, panel: true }] : []),
    ...(group.hidden > 0 ? [{ words: `${group.hidden} not shown` }] : []),
  ];

  /** Between two rows of a stack's group, the PRs nobody reviewed: "3 not reviewed · 7–9 of
   * 40", which opens the stack's panel, where each has Request review; one PR alone links to GitHub. */
  const GapItem = (g: { group: StackGroup; between: StackPr[] }) => {
    const first = () => g.between[0];
    const last = () => g.between[g.between.length - 1];
    const places = () => (g.between.length === 1 ? `${first().position} of ${g.group.size}` : `${first().position}–${last().position} of ${g.group.size}`);
    return (
      <li class="w-stack-gap">
        <button type="button" class="w-link" aria-controls="stack-panel" onClick={(event) => props.stackPanel.open(props.list, g.group.id, event.currentTarget)}>
          {g.between.length} not reviewed
        </button>
        {` · ${places()}`}
        <Show when={g.between.length === 1}>
          {" · "}
          <a
            class="w-link"
            href={prUrl(first().repo, first().pr)}
            onClick={(event) => {
              event.preventDefault();
              void store.openUrl(prUrl(first().repo, first().pr)).catch(() => undefined);
            }}
          >
            #{first().pr}
          </a>
        </Show>
      </li>
    );
  };

  /** A stack's group in a section: a header with a checkbox that selects each of its reviews an action
   * fits; a chevron that folds the group; how many of the stack's PRs it holds and the branch the
   * bottom PR merges into, which a click opens the stack's panel with, or closes it; where the stack's other reviews are, each section's a link to its group; and a ⋯ menu with
   * each action that fits at least one of its reviews, and Select whole stack while other sections hold
   * some; then its rows, bottom first, each with its place in the stack. */
  const StackItem = (p: { group: StackGroup }) => {
    const count = () => p.group.rows.length;
    const what = () => `${count() === 1 ? "the PR" : `the ${count()} PRs`} of stack ${p.group.id} in ${sections().find((s) => s.id === p.group.section)?.title}`;
    const items = (): MenuItem[] => [
      ...actionsFor(p.group.rows).map((action) => ({
        value: action,
        label: countedLabel(action, fitting(p.group.rows, action).length, count()),
        disabled: blocked(action),
      })),
      ...(p.group.others.length > 0 ? [{ value: "whole-stack", label: "Select whole stack" }] : []),
    ];
    return (
      <li class="w-stack" data-stack={p.group.id} data-group={groupKey(p.group)} data-drop={dropOn(groupKey(p.group))}>
        <div class="w-stack-head" data-selected={view.selected() === groupKey(p.group) ? "" : undefined}>
          <input
            type="checkbox"
            class="w-row-check"
            aria-label={`Select ${what()}`}
            disabled={!p.group.rows.some(selectable)}
            checked={everyOf(p.group.rows)}
            prop:indeterminate={someOf(p.group.rows) && !everyOf(p.group.rows)}
            onFocus={() => view.setSelected(groupKey(p.group))}
            onClick={() => checkGroup(p.group)}
          />
          <button
            type="button"
            class="w-stack-fold"
            aria-label={groupOpen(p.group) ? `Fold ${what()}` : `Unfold ${what()}`}
            aria-expanded={groupOpen(p.group) ? "true" : "false"}
            onFocus={() => view.setSelected(groupKey(p.group))}
            onClick={() => view.setFolded(groupKey(p.group), groupOpen(p.group))}
          >
            {groupOpen(p.group) ? <ChevronDownIcon /> : <ChevronRightIcon />}
          </button>
          <button
            type="button"
            class="w-stack-open"
            aria-controls="stack-panel"
            aria-expanded={props.stackPanel.isOpen(props.list, p.group.id) ? "true" : "false"}
            onFocus={() => view.setSelected(groupKey(p.group))}
            onClick={(event) => props.stackPanel.toggle(props.list, p.group.id, event.currentTarget)}
          >
            Stack · {count() === p.group.size ? p.group.size : `${count()} of ${p.group.size}`} PRs · {p.group.base}
            {p.group.author ? ` · by @${p.group.author}` : ""}
          </button>
          <span class="w-stack-elsewhere">
            <For each={elsewhereOf(p.group)}>
              {(part, i) => (
                <>
                  {i() > 0 ? ", " : ""}
                  <Show
                    when={part.to}
                    fallback={
                      <Show when={part.panel} fallback={part.words}>
                        <button type="button" class="w-link" aria-controls="stack-panel" onClick={(event) => props.stackPanel.open(props.list, p.group.id, event.currentTarget)}>
                          {part.words}
                        </button>
                      </Show>
                    }
                  >
                    {(to) => (
                      <button type="button" class="w-link" onClick={() => jump(p.group.id, to())}>
                        {part.words}
                      </button>
                    )}
                  </Show>
                </>
              )}
            </For>
          </span>
          <Show when={items().length > 0}>
            <Menu
              label={`Actions for ${what()}`}
              icon={<EllipsisIcon />}
              items={items()}
              onSelect={(value) => (value === "whole-stack" ? checkWholeStack(p.group.id) : void run(value as RowAction, p.group.rows))}
            />
          </Show>
        </div>
        <Show when={groupOpen(p.group)}>
          <ul class="w-rows w-stack-rows" aria-label={`Stack · ${count()} of ${p.group.size} PRs onto ${p.group.base}`}>
            <For each={p.group.rows} keyed={(row) => row.id}>
              {(row) => (
                <>
                  <Show when={p.group.gaps.get(row().id)}>{(between) => <GapItem group={p.group} between={between()} />}</Show>
                  <RowItem row={row()} from={p.group.section} place={`${row().stack!.position} of ${p.group.size}`} byline={!!p.group.author} />
                </>
              )}
            </For>
          </ul>
        </Show>
      </li>
    );
  };

  return (
    <>
      <div class="w-list-top" ref={(element: HTMLDivElement) => (top = element)}>
        <Show when={checkedRows().length > 0} fallback={<div class="w-list-line">{props.summary}</div>}>
          <div class="w-list-line w-bulk" role="region" aria-label="Selected reviews">
            <span class="w-bulk-count">{selectedWords()}</span>
            <For each={actionsFor(checkedRows())}>
              {(action) => (
                <Button disabled={blocked(action)} onClick={() => void run(action, checkedRows())}>
                  {countedLabel(action, fitting(checkedRows(), action).length, checkedRows().length)}
                </Button>
              )}
            </For>
            <span class="w-bulk-keys">Esc clears · x selects · ⌘A selects all shown</span>
            <Button onClick={clear}>Clear</Button>
          </div>
        </Show>
        <LineView line={props.store.state.notice} held={busy()} />
        <FeedbackLine feedback={feedback} held={busy()} />
        <FeedbackLine feedback={rewrites} held={busy()} />
        <LineView line={moveLine()} held={busy()} />
      </div>
      <Show when={sections().length > 0} fallback={<p class="w-empty w-list-empty">{props.empty}</p>}>
        <div
          class="w-sections"
          ref={(element: HTMLDivElement) => {
            body = element;
          }}
        >
          {/* Keyed by section and by run, so a new read of the reviews keeps an open ⋯ menu open. */}
          <For each={sections()} keyed={(section) => section.id}>
            {(section) => (
              <section class="w-section" data-section={section().id} data-drop={dropOn(`section:${section().id}`)}>
                <div class="w-section-head">
                  <input
                    type="checkbox"
                    class="w-check-all"
                    aria-label={selectAllWords(section())}
                    disabled={!section().rows.some(selectable)}
                    checked={everyOf(section().rows)}
                    prop:indeterminate={someOf(section().rows) && !everyOf(section().rows)}
                    onClick={() => checkSection(section())}
                  />
                  <h2 class="w-section-title">
                    <button
                      type="button"
                      class="w-section-fold"
                      aria-expanded={view.folded(section().id) ? "false" : "true"}
                      onClick={() => view.setFolded(section().id, !view.folded(section().id))}
                    >
                      {view.folded(section().id) ? <ChevronRightIcon /> : <ChevronDownIcon />}
                      <StatusDot status={section().dot} />
                      <span>
                        {section().title} · {countOf(section())}
                      </span>
                    </button>
                  </h2>
                  <Show when={linkOf(section())}>
                    {(action) => (
                      <button type="button" class="w-link" disabled={busy()} onClick={() => void run(action(), section().rows, true)}>
                        {sectionLabel(section(), action())}
                      </button>
                    )}
                  </Show>
                  <Show when={sectionItems(section()).length > 0}>
                    <Menu
                      label={`Actions for ${section().title}`}
                      icon={<EllipsisIcon />}
                      items={sectionItems(section())}
                      onSelect={(value) => void run(value as RowAction, section().rows)}
                    />
                  </Show>
                </div>
                <Show when={!view.folded(section().id)}>
                  <ul class="w-rows" aria-label={section().title}>
                    <For each={entriesIn(section())} keyed={(entry) => (entry.row ? entry.row.id : groupKey(entry.group))}>
                      {(entry) => (
                        <>
                          <Show when={firstQueued(section()) === (entry().row ? entry().row!.id : groupKey(entry().group!))}>
                            <li role="presentation" class="w-queue-head">
                              {section().rows.some((row) => row.running)
                                ? "Queued · they start in this order as the running reviews finish"
                                : "Queued · they start in this order"}
                            </li>
                          </Show>
                          <Show when={entry().group} fallback={<RowItem row={entry().row!} from={section().id} section={section()} />}>
                            {(group) => <StackItem group={group()} />}
                          </Show>
                        </>
                      )}
                    </For>
                  </ul>
                  <Show when={section().entries.length > entriesIn(section()).length}>
                    <div class="w-more">
                      <Button onClick={() => view.setLimit(section().id, view.limit(section().id) + MORE_ROWS)}>
                        Show {Math.min(MORE_ROWS, section().entries.length - entriesIn(section()).length)} more
                      </Button>
                      <Show when={section().entries.length - entriesIn(section()).length > MORE_ROWS}>
                        <Button onClick={() => view.setLimit(section().id, Infinity)}>Show all {section().entries.length}</Button>
                      </Show>
                    </div>
                  </Show>
                </Show>
              </section>
            )}
          </For>
        </div>
      </Show>
      {/* Mounted only while it asks, since the list's keys stand aside for any dialog in the page. */}
      <Show when={confirming()}>
        {(asked) => (
          <ConfirmDialog
            open
            title={ACTIONS[asked().action].question?.(plural(asked().rows.length, "review")) ?? `${ACTIONS[asked().action].counted(plural(asked().rows.length, "review"))}?`}
            confirmLabel={`${ACTIONS[asked().action].verb} ${plural(asked().rows.length, "review")}`}
            onConfirm={() => {
              const { action, rows, left } = asked();
              setConfirming(null);
              void apply(rows, action, left);
            }}
            onCancel={() => setConfirming(null)}
          >
            <p>{(asked().rows.every((row) => row.local) && ACTIONS[asked().action].asksLocal) || ACTIONS[asked().action].asks}</p>
            <Show when={asked().left.length}>
              {(kept) => (
                <p>
                  {plural(kept(), "other review")} {kept() === 1 ? "stays" : "stay"}, since {ACTIONS[asked().action].label} doesn't apply to{" "}
                  {kept() === 1 ? "it" : "them"}.
                </p>
              )}
            </Show>
          </ConfirmDialog>
        )}
      </Show>
    </>
  );
}
