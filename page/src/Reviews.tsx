import { createMemo, createSignal, For, onSettled, Show, untrack } from "solid-js";
import type { JSX } from "@solidjs/web";
import { Button, ConfirmDialog, EllipsisIcon, Menu, SearchIcon, StatusDot, type MenuItem } from "@prompting-time/ui";
import manifest from "../../prompting-time-plugin.json";
import type { Dot, ListedReview, StatusItem, StatusReview } from "./protocol";
import type { Outcome, PageStore, Span } from "./store";
import { TabHeader } from "./TabHeader";
import { plural, shortDate } from "./text";

/** The groups prompting-time-plugin.json declares for status format 2, the ones that wait on the user
 * first, then by their order. */
const GROUPS = [...manifest.status.groups].sort((a, b) => Number(b.needs_you) - Number(a.needs_you) || a.order - b.order);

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

/** How many rows a list shows at first, and how many more each Show more adds. */
export const PAGE = 50;

/** What the Reviews and Past reviews tabs keep while a review is open, so Back finds the list as it
 * was: the search, the group, the row j and k selected, whether Reviews shows the older reviews that
 * still wait on the user, and how many rows each list shows, which a new search, group, or span
 * starts over at PAGE. */
export function createListFilters() {
  const [query, setQuery] = createSignal("");
  const [group, setGroup] = createSignal<string | null>(null);
  const [selected, setSelected] = createSignal<string | null>(null);
  const [pastQuery, setPastQuery] = createSignal("");
  const [pastSelected, setPastSelected] = createSignal<string | null>(null);
  const [older, setOlder] = createSignal(false);
  const [limit, setLimit] = createSignal(PAGE);
  const [pastLimit, setPastLimit] = createSignal(PAGE);
  const restart = () => {
    setLimit(PAGE);
    setPastLimit(PAGE);
  };
  return {
    query,
    setQuery: (value: string) => (setQuery(value), restart()),
    group,
    setGroup: (value: string | null) => (setGroup(value), restart()),
    selected,
    setSelected,
    pastQuery,
    setPastQuery: (value: string) => (setPastQuery(value), restart()),
    pastSelected,
    setPastSelected,
    older,
    setOlder: (value: boolean) => (setOlder(value), restart()),
    limit,
    setLimit,
    pastLimit,
    setPastLimit,
    restart,
  };
}
export type ListFilters = ReturnType<typeof createListFilters>;

/** One row of a list: a review, its status as a dot and a word, and the actions its ⋯ menu offers. */
interface Row {
  id: string;
  route: string;
  title: string;
  detail: string;
  /** The day its review started, for a review from before today. */
  day: string | null;
  dot: Dot;
  word: string;
  /** What the search looks in: the title, the repo, the PR number, and the author. */
  text: string;
  menu: RowAction[];
  /** Whether its review still runs, which keeps Remove and Rerun from it. */
  running: boolean;
}

type RowAction = "skip" | "unskip" | "remove" | "restore" | "retry";

/** What each row action calls, and how its notice words what it did: `what` is the review's quoted
 * title, or "3 reviews". Skip and Remove offer Undo, which is Undo skip and Restore. */
const ACTIONS: Record<
  RowAction,
  { label: string; command: "skip" | "remove" | "retry"; flags: string[]; done(what: string, outcomes: Outcome[]): string; undo?: RowAction }
> = {
  skip: { label: "Skip", command: "skip", flags: [], done: (what) => `Skipped ${what}.`, undo: "unskip" },
  unskip: {
    label: "Undo skip",
    command: "skip",
    flags: ["--undo"],
    done: (what, outcomes) => `${what} ${outcomes.length === 1 ? "is" : "are"} no longer skipped.`,
  },
  remove: { label: "Remove from the list", command: "remove", flags: [], done: (what) => `Removed ${what} from the list.`, undo: "restore" },
  restore: { label: "Restore to the list", command: "remove", flags: ["--undo"], done: (what) => `Restored ${what} to the list.` },
  // Rerun calls the manifest's retry action, which keeps its name from before the rename. One rerun
  // says what whooper-rerun printed: which PR at which head the next round reviews.
  retry: {
    label: "Rerun",
    command: "retry",
    flags: [],
    done: (_, outcomes) => (outcomes.length === 1 ? outcomes[0].printed! : `Queued ${plural(outcomes.length, "rerun")}.`),
  },
};
const ORDER = Object.keys(ACTIONS) as RowAction[];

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
  [title, detail, review?.repo, review ? `#${review.pr}` : null, review?.author ? `@${review.author}` : null].filter(Boolean).join(" ");

const quoted = (title: string) => `“${title}”`;

/** The day a review started, as a row shows it, when that was before today; null for today's. */
const earlierDay = (iso: string) => (new Date(iso).toDateString() === new Date().toDateString() ? null : shortDate(iso));

/** A review of whooper-reviews that has a status format 2 item: its PR's newest, not removed. */
type Current = ListedReview & { item: StatusItem };

/** Whether review started in the span whooper-reviews listed, rather than before it, as one that waits on the user. */
function inSpan(store: PageStore, review: ListedReview): boolean {
  const since = store.state.listed?.since;
  return !since || Date.parse(review.started_at) >= Date.parse(since);
}

/** The words for "reviews from today" in a list's count, with how many it shows of them: "50 of 73
 * reviews from today", "12 reviews from the last 7 days", or "No reviews from today". */
function countWords(shown: number, total: number, noun: string, span: Span): string {
  const words = spanOf(span).words;
  if (total === 0) return `No ${noun}s ${words}`.trim();
  return `${shown < total ? `${shown} of ` : ""}${plural(total, noun)} ${words}`.trim();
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
 * days, or All time, in the groups of status format 2, those that wait on the user first, with a
 * search by title, repo, PR number, or author, and one chip per group with its count. The reviews
 * from before the span that still wait on the user fold to one line that counts them, which Show
 * them opens, so the span leaves none out unsaid. The list shows 50 rows, then 50 more or all of them
 * on request, under a line that says how many it shows of how many. Each row opens its review, and
 * its ⋯ menu skips it or undoes the skip, removes it from the list, or reruns it, as the bar does
 * for the rows the user selects. Removed reviews move to Past reviews, which restores them.
 */
export function ReviewsTab(props: { store: PageStore; filters: ListFilters }) {
  const store = props.store;
  const f = props.filters;
  const rowOf = (review: Current): Row => {
    const item = review.item;
    const group = GROUPS.find((g) => g.id === item.group);
    const actions = item.actions ?? [];
    const menu: RowAction[] = [];
    if (actions.includes("skip")) menu.push("skip");
    else if (review.skipped_by_user) menu.push("unskip");
    if (actions.includes("remove")) menu.push("remove");
    if (actions.includes("retry")) menu.push("retry");
    return {
      id: item.id,
      route: item.route,
      title: item.title,
      detail: item.detail ?? "",
      day: earlierDay(review.started_at),
      dot: item.dot,
      word: group?.title ?? item.group,
      text: searchText(item.title, item.detail ?? "", review),
      menu,
      running: review.outcome === "running",
    };
  };
  const current = () => (store.state.listed?.reviews ?? []).filter((review): review is Current => review.item !== null);
  const found = (reviews: Current[]) =>
    reviews.filter((review) => matches(f.query(), searchText(review.item.title, review.item.detail ?? "", review)));
  // The store replaces the list whole on each read, so what derives from it tracks the list and the
  // filters, not each review's fields, which for a long span number in the thousands.
  const derive = <T,>(compute: () => T) =>
    createMemo(() => {
      void [store.state.listed, f.query(), f.group(), f.older()];
      return untrack(compute);
    });
  // The reviews of the span, and the older ones that wait on the user, that the search finds.
  const recent = derive(() => found(current().filter((review) => inSpan(store, review))));
  const older = derive(() => found(current().filter((review) => !inSpan(store, review))));
  const listed = () => [...recent(), ...(f.older() ? older() : [])];
  const inGroup = (reviews: Current[]) => reviews.filter((review) => f.group() === null || review.item.group === f.group());
  const counts = derive(() => {
    const byGroup = new Map<string, number>();
    for (const review of listed()) byGroup.set(review.item.group, (byGroup.get(review.item.group) ?? 0) + 1);
    return { byGroup, recent: inGroup(recent()).length, older: inGroup(older()).length };
  });
  const countIn = (group: string) => counts().byGroup.get(group) ?? 0;
  const rank = (review: Current) => GROUPS.findIndex((g) => g.id === review.item.group);
  const rows = derive(() =>
    inGroup(listed())
      .sort((a, b) => rank(a) - rank(b) || Date.parse(b.item.updated_at) - Date.parse(a.item.updated_at))
      .map(rowOf),
  );
  const words = () => {
    const waiting = waitingCount(store);
    return waiting === 0 ? "Nothing waiting on you" : `${waiting} waiting on you`;
  };
  const summary = () => {
    const shown = Math.min(rows().length, f.limit());
    const fromSpan = counts().recent;
    const earlier = counts().older;
    if (!f.older()) return { words: countWords(shown, fromSpan, "review", store.state.span), earlier };
    const total = fromSpan + earlier;
    const span = spanOf(store.state.span).words;
    return {
      words: `${shown < total ? `${shown} of ` : ""}${plural(total, "review")}: ${fromSpan} ${span} and ${earlier} older ${earlier === 1 ? "one that still waits" : "ones that still wait"} on you`,
      earlier,
    };
  };
  return (
    <>
      <TabHeader store={store} title="Reviews" words={words()} />
      <div class="w-tab-body">
        <Loaded store={store}>
          <div class="w-toolbar">
            <SearchBox label="Search reviews" value={f.query()} onInput={f.setQuery} />
            <SpanMenu store={store} filters={f} />
            <div class="w-chips" role="group" aria-label="Show reviews">
              <button type="button" class="w-chip" aria-pressed={f.group() === null ? "true" : "false"} onClick={() => f.setGroup(null)}>
                All · {listed().length}
              </button>
              <For each={GROUPS.filter((group) => countIn(group.id) > 0 || f.group() === group.id)}>
                {(group) => (
                  <button
                    type="button"
                    class="w-chip"
                    aria-pressed={f.group() === group.id ? "true" : "false"}
                    onClick={() => f.setGroup(f.group() === group.id ? null : group.id)}
                  >
                    {group.title} · {countIn(group.id)}
                  </button>
                )}
              </For>
            </div>
          </div>
          <RowList
            store={store}
            label="Reviews"
            rows={rows()}
            limit={f.limit()}
            onMore={f.setLimit}
            summary={
              <>
                <span>{summary().words}</span>
                <Show when={summary().earlier > 0 && store.state.span !== "all"}>
                  <Show
                    when={f.older()}
                    fallback={
                      <>
                        <span>{` · ${summary().earlier} older ${summary().earlier === 1 ? "one still waits" : "ones still wait"} on you`}</span>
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
            selected={f.selected()}
            onSelected={f.setSelected}
            empty={<Nothing store={store} filters={f} filtered={f.query() !== "" || f.group() !== null} noun="review" />}
          />
        </Loaded>
      </div>
    </>
  );
}

/**
 * The Past reviews tab at /past: each review of the span that the Reviews tab doesn't list, newest
 * first: the ones the user removed, which its ⋯ menu restores, and earlier reviews of a pull request
 * that a newer review replaced. It shows 50 rows at first, as Reviews does.
 */
export function PastTab(props: { store: PageStore; filters: ListFilters }) {
  const store = props.store;
  const f = props.filters;
  const rowOf = (review: ListedReview): Row => {
    const title = review.title ?? `${review.repo ?? ""}#${review.pr}`;
    const author = review.author ? `@${review.author}` : null;
    const detail = [review.repo ? `${review.repo}#${review.pr}` : `#${review.pr}`, author, shortDate(review.ended_at ?? review.started_at)]
      .filter(Boolean)
      .join(" · ");
    return {
      id: review.run_id,
      route: `/reviews/${review.run_id}`,
      title,
      detail,
      day: null,
      dot: "idle",
      word: review.removed_by_user ? "Removed" : "Earlier review",
      text: searchText(title, detail, review),
      menu: review.removed_by_user ? ["restore"] : [],
      running: review.outcome === "running",
    };
  };
  // whooper-reviews gives no item to a review the user removed or a newer review replaced.
  // As in Reviews, the rows track the list the store replaces whole, and the search.
  const rows = createMemo(() => {
    void [store.state.listed, f.pastQuery()];
    return untrack(() =>
      (store.state.listed?.reviews ?? [])
        .filter((review) => review.item === null && inSpan(store, review))
        .map(rowOf)
        .filter((row) => matches(f.pastQuery(), row.text)),
    );
  });
  return (
    <>
      <TabHeader store={store} title="Past reviews" words="Removed and earlier reviews" />
      <div class="w-tab-body">
        <Loaded store={store}>
          <div class="w-toolbar">
            <SearchBox label="Search past reviews" value={f.pastQuery()} onInput={f.setPastQuery} />
            <SpanMenu store={store} filters={f} />
          </div>
          <RowList
            store={store}
            label="Past reviews"
            rows={rows()}
            limit={f.pastLimit()}
            onMore={f.setPastLimit}
            summary={<span>{countWords(Math.min(rows().length, f.pastLimit()), rows().length, "past review", store.state.span)}</span>}
            selected={f.pastSelected()}
            onSelected={f.setPastSelected}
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

function SearchBox(props: { label: string; value: string; onInput: (value: string) => void }) {
  return (
    <label class="w-search">
      <SearchIcon />
      <input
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

/** Whether the key goes to text the user types in; a checkbox takes no text, so the list's keys work there. */
const typing = (event: KeyboardEvent) =>
  event.target instanceof HTMLElement &&
  (event.target.isContentEditable ||
    ["TEXTAREA", "SELECT"].includes(event.target.tagName) ||
    (event.target instanceof HTMLInputElement && event.target.type !== "checkbox"));

/** Whether a menu or dialog is open, which takes the keys, Escape among them, for itself. */
const covered = () =>
  [...document.querySelectorAll('[role="dialog"], [role="alertdialog"], [role="menu"]:not([hidden])')].some((element) => element.checkVisibility?.() ?? true);

/** What a bulk action left alone, and why: "Left “Title” alone: still running." */
function leftWords(action: RowAction, left: Row[]): string {
  const what = (rows: Row[]) => (rows.length === 1 ? quoted(rows[0].title) : `${rows.length} reviews`);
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
 * The rows, the first `limit` of them with Show more and Show all under them, and what the last row
 * action did, with Undo for a skip or a removal. j and k select the next and previous row shown, as
 * they step through the walkthrough's places, from the first or the last and around, and move the
 * focus to it; Enter opens it, also once the focus left the rows for the page itself, as after Back to
 * the list. Not while typing, with a modifier, or while a menu or dialog is open, where Escape closes it.
 *
 * Above the rows, one line says how many it shows, `summary`, beside a checkbox that selects every row
 * shown. Each row has a checkbox too, shown on the selected row and on every row once one is checked:
 * x checks or unchecks the selected row, Shift and a click checks or unchecks every row from the last
 * one checked or unchecked, a row's ⋯ menu has Select, ⌘A checks every row shown, and Escape unchecks
 * them all. The line then says how many are selected, offers Select all for the rows past the limit
 * once every row shown is checked, and each action that fits at least one checked row. It runs on
 * the checked rows it fits with one call, and says what it did and which rows it left alone and why;
 * Remove on more than one asks first, with how many. The line counts and acts on only the checked rows
 * the search, group, and span find; a checked row the search hides stays checked, unseen, until an
 * action or Escape. The rows whose call failed, and those an action left alone, stay checked; the
 * failed ones beside why.
 */
function RowList(props: {
  store: PageStore;
  label: string;
  rows: Row[];
  limit: number;
  onMore(limit: number): void;
  summary: JSX.Element;
  selected: string | null;
  onSelected(id: string): void;
  empty: JSX.Element;
}) {
  const store = props.store;
  let list: HTMLUListElement | undefined;
  const buttonOf = (id: string) => list?.querySelector<HTMLButtonElement>(`[data-row="${CSS.escape(id)}"] .w-row-open`) ?? null;
  const shown = createMemo(() => props.rows.slice(0, props.limit));

  const [checked, setChecked] = createSignal<ReadonlySet<string>>(new Set());
  // The row last checked or unchecked, where a Shift-click's range starts.
  let anchor: string | null = null;
  const checkedRows = createMemo(() => props.rows.filter((row) => checked().has(row.id)));
  const everyShown = () => shown().length > 0 && shown().every((row) => checked().has(row.id));
  const bulkActions = () => {
    const rows = checkedRows();
    return ORDER.filter((action) => rows.some((row) => row.menu.includes(action)));
  };

  /** Checks or unchecks row, or with range every row shown from the anchor to it, and selects it. */
  function check(row: Row, on: boolean, range: boolean) {
    const rows = shown();
    const to = rows.findIndex((r) => r.id === row.id);
    const from = range && anchor !== null ? rows.findIndex((r) => r.id === anchor) : -1;
    const ids = from < 0 || to < 0 ? [row.id] : rows.slice(Math.min(from, to), Math.max(from, to) + 1).map((r) => r.id);
    const next = new Set(checked());
    for (const id of ids) {
      if (on) next.add(id);
      else next.delete(id);
    }
    setChecked(next);
    anchor = row.id;
    props.onSelected(row.id);
  }

  /** Checks rows besides the ones checked already. */
  function checkAll(rows: Row[]) {
    setChecked(new Set([...checked(), ...rows.map((row) => row.id)]));
    anchor = null;
  }

  function clear() {
    setChecked(new Set<string>());
    anchor = null;
  }

  onSettled(() => {
    const keys = (event: KeyboardEvent) => {
      if (event.defaultPrevented || typing(event) || event.altKey) return;
      const all = (event.metaKey || event.ctrlKey) && !event.shiftKey && event.key.toLowerCase() === "a";
      if (!all && (event.metaKey || event.ctrlKey)) return;
      if (!all && !["j", "k", "Enter", "x", "Escape"].includes(event.key)) return;
      if (covered()) return;
      const rows = untrack(shown);
      const now = rows.findIndex((row) => row.id === untrack(() => props.selected));
      if (all) {
        event.preventDefault();
        checkAll(rows);
        return;
      }
      if (event.key === "Escape") {
        if (untrack(checked).size === 0) return;
        event.preventDefault();
        clear();
        return;
      }
      if (event.key === "x") {
        if (now < 0) return;
        event.preventDefault();
        check(rows[now], !untrack(checked).has(rows[now].id), false);
        return;
      }
      if (event.key === "Enter") {
        // A focused button, a selected row's among them, takes Enter itself.
        if (now < 0 || (document.activeElement && document.activeElement !== document.body)) return;
        event.preventDefault();
        store.open(rows[now].route);
        return;
      }
      if (rows.length === 0) return;
      event.preventDefault();
      const by = event.key === "j" ? 1 : -1;
      const next = rows[now < 0 ? (by > 0 ? 0 : rows.length - 1) : (now + by + rows.length) % rows.length];
      props.onSelected(next.id);
      const button = buttonOf(next.id);
      button?.focus();
      button?.scrollIntoView?.({ block: "nearest" });
    };
    document.addEventListener("keydown", keys);
    return () => document.removeEventListener("keydown", keys);
  });
  const [notice, setNotice] = createSignal<{ text: string; undo?: () => void } | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  // The removal Remove waits to confirm: the rows it removes, and the checked rows it leaves alone.
  const [confirming, setConfirming] = createSignal<{ rows: Row[]; left: Row[] } | null>(null);

  /** Runs action on rows with one call, and says what it did, with Undo for a skip or a removal, unless
   * it is that Undo, which rows of `left` it did not run on and why, and which calls failed and why;
   * returns the rows that failed. */
  async function apply(rows: Row[], action: RowAction, say = true, left: Row[] = []): Promise<Row[]> {
    const { command, flags, done, undo } = ACTIONS[action];
    setError(null);
    setNotice(null);
    const outcomes = rows.length > 0 ? await store.actOn(command, rows.map((row) => row.id), flags) : [];
    const worked = rows.filter((_, i) => outcomes[i].error === undefined);
    const failed = rows.filter((_, i) => outcomes[i].error !== undefined);
    if (say && (worked.length > 0 || left.length > 0)) {
      const what = worked.length === 1 ? quoted(worked[0].title) : `${worked.length} reviews`;
      const did = worked.length > 0 ? done(what, outcomes.filter((outcome) => outcome.error === undefined)) : "";
      setNotice({
        text: [did, leftWords(action, left)].filter(Boolean).join(" "),
        undo: undo && worked.length > 0 ? () => void apply(worked, undo, false) : undefined,
      });
    }
    // One review's failure reads as before: the command's own words.
    if (failed.length > 0)
      setError(rows.length === 1 ? outcomes[0].error! : failed.map((row) => `${quoted(row.title)}: ${outcomes[rows.indexOf(row)].error}`).join("\n"));
    return failed;
  }

  /** Runs action on the checked rows it fits, after a confirmation for a removal of more than one. */
  async function applyChecked(action: RowAction) {
    const rows = checkedRows();
    const fit = rows.filter((row) => row.menu.includes(action));
    const left = rows.filter((row) => !row.menu.includes(action));
    if (action === "remove" && fit.length > 1) setConfirming({ rows: fit, left });
    else await finish(action, fit, left);
  }

  async function finish(action: RowAction, fit: Row[], left: Row[]) {
    const failed = await apply(fit, action, true, left);
    setChecked(new Set([...failed, ...left].map((row) => row.id)));
    anchor = null;
  }

  const menuItems = (row: Row): MenuItem[] => [
    { value: "open", label: "Open" },
    { value: "select", label: "Select" },
    ...row.menu.map((action) => ({ value: action, label: ACTIONS[action].label, disabled: store.held() })),
  ];
  const onMenu = (row: Row, value: string) => {
    if (value === "open") store.open(row.route);
    else if (value === "select") check(row, true, false);
    else void apply([row], value as RowAction);
  };

  return (
    <>
      <Show
        when={checkedRows().length > 0}
        fallback={
          <div class="w-list-line">
            <Show when={shown().length > 0}>
              <input type="checkbox" class="w-check-all" aria-label="Select every review shown" checked={false} onClick={() => checkAll(shown())} />
            </Show>
            {props.summary}
          </div>
        }
      >
        <div class="w-list-line w-bulk" role="region" aria-label="Selected reviews">
          <input
            type="checkbox"
            class="w-check-all"
            aria-label={everyShown() ? "Unselect every review" : "Select every review shown"}
            checked={everyShown()}
            onClick={() => (everyShown() ? clear() : checkAll(shown()))}
          />
          <span class="w-bulk-count">{checkedRows().length} selected</span>
          <Show when={everyShown() && checkedRows().length < props.rows.length}>
            <button type="button" class="w-link" onClick={() => checkAll(props.rows)}>
              Select all {props.rows.length}
            </button>
          </Show>
          <For each={bulkActions()}>
            {(action) => (
              <Button disabled={store.held()} onClick={() => void applyChecked(action)}>
                {ACTIONS[action].label}
              </Button>
            )}
          </For>
          <span class="w-spacer" />
          <span class="w-bulk-keys">x selects · ⌘A selects all shown · Esc clears</span>
          <Button onClick={clear}>Clear</Button>
        </div>
      </Show>
      <Show when={notice()}>
        {(current) => (
          <div class="w-notice" role="status">
            <span>{current().text}</span>
            <Show when={current().undo}>
              {(undo) => (
                <button type="button" class="w-link" disabled={store.held()} onClick={() => undo()()}>
                  Undo
                </button>
              )}
            </Show>
          </div>
        )}
      </Show>
      <Show when={error()}>
        {(text) => (
          <p class="w-error w-error-lines" role="alert">
            {text()}
          </p>
        )}
      </Show>
      <Show when={props.rows.length > 0} fallback={<p class="w-empty">{props.empty}</p>}>
        <ul
          class="w-rows"
          aria-label={props.label}
          data-checking={checkedRows().length > 0 ? "" : undefined}
          ref={(element: HTMLUListElement) => {
            list = element;
          }}
        >
          {/* Keyed by run, so a new read of the reviews keeps an open ⋯ menu open. */}
          <For each={shown()} keyed={(row) => row.id}>
            {(row) => (
              <li class="w-row" data-row={row().id} data-selected={props.selected === row().id ? "" : undefined}>
                <input
                  type="checkbox"
                  class="w-row-check"
                  aria-label={`Select ${row().title}`}
                  checked={checked().has(row().id)}
                  onFocus={() => props.onSelected(row().id)}
                  onClick={(e) => check(row(), e.currentTarget.checked, e.shiftKey)}
                />
                <button type="button" class="w-row-open" onFocus={() => props.onSelected(row().id)} onClick={() => store.open(row().route)}>
                  <span class="w-row-status">
                    <StatusDot status={row().dot} />
                    {row().word}
                  </span>
                  <span class="w-row-title">{row().title}</span>
                  <span class="w-row-detail">
                    {row().day ? `${row().detail} · ${row().day}` : row().detail}
                  </span>
                </button>
                <Menu label={`Actions for ${row().title}`} icon={<EllipsisIcon />} items={menuItems(row())} onSelect={(value) => onMenu(row(), value)} />
              </li>
            )}
          </For>
        </ul>
        <Show when={props.rows.length > shown().length}>
          <div class="w-more">
            <Button onClick={() => props.onMore(props.limit + PAGE)}>Show {Math.min(PAGE, props.rows.length - shown().length)} more</Button>
            <Show when={props.rows.length - shown().length > PAGE}>
              <Button onClick={() => props.onMore(Infinity)}>Show all {props.rows.length}</Button>
            </Show>
          </div>
        </Show>
      </Show>
      {/* Mounted only while it asks, since the list's keys stand aside for any dialog in the page. */}
      <Show when={confirming()}>
        {(removal) => (
          <ConfirmDialog
            open
            title={`Remove ${removal().rows.length} reviews from the list?`}
            confirmLabel={`Remove ${removal().rows.length} reviews`}
            onConfirm={() => {
              const { rows, left } = removal();
              setConfirming(null);
              void finish("remove", rows, left);
            }}
            onCancel={() => setConfirming(null)}
          >
            <p>
              They move to Past reviews, where Restore puts them back, and Whooper reviews their pull requests again only after a new
              review request or a Rerun. Their files stay.
            </p>
            <Show when={removal().left.length}>
              {(kept) => (
                <p>
                  {plural(kept(), "other selected review")} {kept() === 1 ? "stays" : "stay"}, since Remove from the list doesn't apply
                  to {kept() === 1 ? "it" : "them"}.
                </p>
              )}
            </Show>
          </ConfirmDialog>
        )}
      </Show>
    </>
  );
}
