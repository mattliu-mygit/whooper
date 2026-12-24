import { createMemo, createSignal, flush, For, Show, untrack } from "solid-js";
import type { FileDiffMetadata, LineRange } from "solid-ditto";
import { CallError } from "solid-ditto/plugin-page";
import type { PageStore } from "./store";
import { canShowMore, drawnFile, gapsOf, merged, MORE_LINES, NOTHING_LOADED, unread, withLines, type Gap, type Loaded } from "./lineWindows";
import { plural } from "./text";

/** Which lines of one file the page shows past the patch's, and the head lines it read for them. */
interface Widened {
  windows: LineRange[];
  loaded: Loaded;
}

/** What a click on a hidden-lines bar shows: 20 lines above the code below it, every hidden line, or 20 below the code above it. */
type How = "up" | "all" | "down";

/** The key of a gap's bar, which stays the same while ↑ shows lines in it: its place and first line. */
const keyOf = (gap: Gap) => (gap.at === "bottom" ? "bottom" : `${gap.at}:${gap.from}`);

/** The nearest element above element that scrolls up and down, or null. */
function scrollerOf(element: HTMLElement | undefined): HTMLElement | null {
  for (let at = element?.parentElement ?? null; at; at = at.parentElement) {
    const overflow = getComputedStyle(at).overflowY;
    if ((overflow === "auto" || overflow === "scroll") && at.scrollHeight > at.clientHeight) return at;
  }
  return null;
}

/** Whooper's refusal without its command's name, as a sentence: "Can't load more lines: …". */
function refusalText(error: unknown): string {
  const said = (error instanceof CallError && error.failure.stderr?.trim()) || (error instanceof Error ? error.message : String(error));
  const why = said.replace(/^whooper-show: /, "").replace(/^can't load more lines: /, "").replace(/\.$/, "");
  return `Can't load more lines: ${why}.`;
}

/**
 * Show more lines for one code block: a file of a patch, whole or in line excerpts (`start`, the
 * windows it shows at first), with the bars above, between, and below its code that show 20 more
 * lines or every hidden line. What a block widened stays, per file, while the block lives, through
 * re-reads of the review. `root` is the block's element, which takes the focus when the bar clicked
 * goes away, as when every hidden line shows. `context` is how many unchanged lines the patch has
 * around each change, which tells where a file ends.
 */
export function createMoreLines(props: {
  store: PageStore;
  path: () => string;
  file: () => FileDiffMetadata | null;
  start: (file: FileDiffMetadata) => LineRange[];
  context: number;
  root: () => HTMLElement | undefined;
}) {
  const [widened, setWidened] = createSignal<ReadonlyMap<string, Widened>>(new Map());
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<{ path: string; key: string; text: string } | null>(null);
  const expandable = createMemo(() => {
    const file = props.file();
    return canShowMore(file) ? file : null;
  });
  const now = createMemo((): Widened | null => {
    const file = expandable();
    if (!file) return null;
    return widened().get(props.path()) ?? { windows: props.start(file), loaded: NOTHING_LOADED };
  });
  /** The file to draw once the block shows more lines than the patch; null while it shows the patch's. */
  const file = createMemo(() => {
    const base = expandable();
    const shown = widened().get(props.path());
    return base && shown ? drawnFile(base, shown.windows, shown.loaded) : null;
  });
  const gaps = createMemo((): Gap[] => {
    const base = expandable();
    const shown = now();
    return base && shown ? gapsOf(base, shown.windows, shown.loaded, props.context) : [];
  });

  // A busy bar's buttons are aria-disabled rather than disabled, which would take the focus off the
  // button clicked; show ignores a click while a read runs.
  /** Shows the lines how asks for in gap, reading the head lines it lacks first, then puts the focus
   * back on the gap's bar, or on the block when the bar went. */
  async function show(gap: Gap, how: How) {
    const base = untrack(expandable);
    const current = untrack(now);
    const path = untrack(props.path);
    if (!base || !current || untrack(busy)) return;
    const key = keyOf(gap);
    const end = (from: number) => (gap.to === null ? from + MORE_LINES - 1 : Math.min(gap.to, from + MORE_LINES - 1));
    const range =
      how === "all" ? { start: gap.from, end: gap.to ?? end(gap.from) }
      : how === "up" ? { start: Math.max(gap.from, (gap.to ?? gap.from) - MORE_LINES + 1), end: gap.to ?? gap.from }
      : { start: gap.from, end: end(gap.from) };
    let loaded = current.loaded;
    const missing = unread(base, loaded, range.start, range.end);
    if (missing) {
      setBusy(true);
      setError(null);
      try {
        const read = await props.store.fileLines(path, missing.start, missing.end);
        loaded = withLines(loaded, read.start, read.lines, read.total);
      } catch (e) {
        setError({ path, key, text: refusalText(e) });
        return;
      } finally {
        setBusy(false);
      }
    }
    const last = loaded.total === null ? range.end : Math.min(range.end, loaded.total);
    const windows = range.start <= last ? merged([...current.windows, { start: range.start, end: last }]) : current.windows;
    // The new lines go below the bar clicked, so what is above it stays and the view keeps its
    // scroll; Pierre's redraw empties the file for a moment, which would scroll the view to the top.
    const scroller = scrollerOf(props.root());
    const scrolled = scroller?.scrollTop ?? 0;
    const keep = () => {
      if (scroller && scroller.scrollTop !== scrolled) scroller.scrollTop = scrolled;
    };
    setError(null);
    setWidened((map) => new Map(map).set(path, { windows, loaded }));
    flush();
    keep();
    // Pierre draws the file again, and the bars it holds with it, a frame or two later.
    requestAnimationFrame(() =>
      requestAnimationFrame(() => {
        keep();
        const root = props.root();
        const bar = root?.querySelector<HTMLButtonElement>(`[data-more="${key}"] button`);
        if (bar) bar.focus({ preventScroll: true });
        else root?.focus({ preventScroll: true });
      }),
    );
  }

  return {
    /** The file to draw, past the patch's lines, or null while the block shows only the patch's. */
    file,
    /** The windows the block shows, as line excerpts of file(). */
    windows: () => now()?.windows ?? [],
    gaps,
    /** The gap above the code, or null. */
    top: () => gaps().find((gap) => gap.at === "top") ?? null,
    /** The gaps between windows, each under the last line above it. */
    between: () => gaps().filter((gap) => gap.at === "between"),
    /** The gap below the code, or null. */
    bottom: () => gaps().find((gap) => gap.at === "bottom") ?? null,
    /** The gap between windows whose first hidden line is from. */
    gapAt: (from: number) => gaps().find((gap) => gap.at === "between" && gap.from === from) ?? null,
    busy,
    errorAt: (gap: Gap) => {
      const shown = error();
      return shown && shown.path === props.path() && shown.key === keyOf(gap) ? shown.text : null;
    },
    show,
  };
}

export type MoreLines = ReturnType<typeof createMoreLines>;

/**
 * The bar for one gap of hidden lines: above the code, "↑ Show 20 more lines" and "Show all N lines
 * above"; between two parts, "↑ Show 20 more lines" and "Show N hidden lines"; below, "↓ Show 20 more
 * lines". A gap of 20 lines or fewer has its one button. Each is a button, so Tab reaches it and Enter
 * or Space clicks it; nothing happens on hover. When Whooper can't read the lines, as for a review
 * whose commit the local clone no longer has, the bar says why.
 */
export function MoreLinesBar(props: { more: MoreLines; gap: Gap }) {
  const rows = () => props.gap.rows;
  const buttons = (): { how: How; text: string }[] => {
    const gap = props.gap;
    if (gap.at === "bottom") return [{ how: "down", text: `↓ Show ${rows() !== null && rows()! < MORE_LINES ? rows() : MORE_LINES} more ${rows() === 1 ? "line" : "lines"}` }];
    const all = gap.at === "top" ? `Show all ${plural(rows()!, "line")} above` : `Show ${rows()} hidden ${rows() === 1 ? "line" : "lines"}`;
    return [...(rows()! > MORE_LINES ? [{ how: "up" as const, text: `↑ Show ${MORE_LINES} more lines` }] : []), { how: "all", text: all }];
  };
  return (
    <div class="more-lines" data-more={keyOf(props.gap)} data-at={props.gap.at} aria-busy={props.more.busy() ? "true" : undefined}>
      <For each={buttons()} keyed={(button) => button.how}>
        {(button) => (
          <button type="button" class="more-lines-button" aria-disabled={props.more.busy() ? "true" : undefined} onClick={() => void props.more.show(props.gap, button().how)}>
            {button().text}
          </button>
        )}
      </For>
      <Show when={props.more.errorAt(props.gap)}>{(text) => <span class="more-lines-error" role="status">{text()}</span>}</Show>
    </div>
  );
}
