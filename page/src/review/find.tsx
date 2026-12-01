import { createContext, createEffect, createSignal, onCleanup, onSettled, Show, untrack, useContext } from "solid-js";
import { ChevronDownIcon, CloseIcon, IconButton, SearchIcon } from "@prompting-time/ui";
import { findPattern } from "./findText";

/**
 * Part of the review the page holds but doesn't draw, such as a file the Diff doesn't show, a place
 * to look not selected, or a folded layer: its text as the page would draw it, where its matches sort
 * among what the page draws (just inside the start or end of `at`, which may sit in the diff's shadow
 * roots), and what draws it. `covers` says which elements hold this text but don't show it, such as
 * the rows of a folded region of the diff, which CSS hides; the find bar skips them.
 */
export type Hidden = {
  at: Element | null | undefined;
  edge: "start" | "end";
  texts: readonly string[];
  reveal(): void;
  covers?(element: Element): boolean;
};

/** Whether root holds node, through the shadow roots between them. */
function holds(root: Element, node: Node): boolean {
  for (let at: Node | null = node; at; at = at.getRootNode() instanceof ShadowRoot ? (at.getRootNode() as ShadowRoot).host : null) {
    if (root.contains(at)) return true;
  }
  return false;
}

/** The button that opens a folded section or a cut description: the one whose aria-controls names
 * `element`, while it says it is closed. */
function opener(element: Element): HTMLElement | null {
  const id = element.id;
  if (!id) return null;
  const button = [...element.ownerDocument.querySelectorAll<HTMLElement>("[aria-controls]")].find((found) => found.getAttribute("aria-controls") === id);
  return button?.getAttribute("aria-expanded") === "false" ? button : null;
}

/** The view the find bar doesn't search, the Diff from the walkthrough or the other way round, and
 * how often the query occurs in it. */
export type OtherView = { name: string; count(pattern: RegExp): number; show(): void };

export type Find = ReturnType<typeof createFind>;

/** What the parts of an open review hold but don't draw, for its find bar. */
export function createFind() {
  // Each part adds its source as it mounts, inside its component, which Solid allows only with ownedWrite.
  const [sources, setSources] = createSignal<readonly (() => readonly Hidden[])[]>([], { ownedWrite: true });
  return {
    sources,
    /** Adds source to what the find bar searches, for as long as the calling component stays mounted. */
    provide(source: () => readonly Hidden[]) {
      setSources((now) => [...now, source]);
      onCleanup(() => setSources((now) => now.filter((item) => item !== source)));
    },
  };
}

/** Gives the review's parts its find bar, to which they add what they don't draw. */
export const FindScope = createContext<Find | null>(null);

/** In a component: adds what it holds but doesn't draw to the review's find bar, if any. */
export function provideHidden(source: () => readonly Hidden[]) {
  useContext(FindScope)?.provide(source);
}

/** ⌘ on a Mac, Ctrl elsewhere, where Ctrl+F in a Mac text box moves the caret instead. */
const MAC = typeof navigator !== "undefined" && /Mac|iPhone|iPad|darwin/i.test(`${navigator.platform} ${navigator.userAgent}`);
export const findKey = (event: KeyboardEvent) => (MAC ? event.metaKey : event.ctrlKey || event.metaKey) && !event.altKey && !event.isComposing;

/** Elements whose text isn't read: hidden ones, the diff's line numbers, boxes the user types in, and the find bar itself. */
const SKIPPED_TAGS = new Set(["STYLE", "SCRIPT", "TEMPLATE", "NOSCRIPT", "TEXTAREA", "INPUT", "SELECT", "OPTION"]);
const skipped = (element: Element) =>
  SKIPPED_TAGS.has(element.tagName) ||
  element.namespaceURI === "http://www.w3.org/2000/svg" ||
  element.hasAttribute("hidden") ||
  element.getAttribute("aria-hidden") === "true" ||
  element.hasAttribute("data-gutter") ||
  element.hasAttribute("data-find-bar") ||
  element.classList.contains("pt-visually-hidden");
/** Elements inside a line of text: a match may run across them, as a code line's highlighted tokens. */
const INLINE_TAGS = new Set(["A", "ABBR", "B", "BDI", "CITE", "CODE", "DEL", "EM", "I", "INS", "KBD", "MARK", "Q", "S", "SAMP", "SMALL", "SPAN", "STRONG", "SUB", "SUP", "TIME", "U", "VAR"]);

/**
 * One match: a range of text the page draws, or a match in hidden text, which `hidden.reveal` draws.
 * `key` is the text of its line or paragraph and where in it the match starts, `dup` how many earlier
 * matches have the same key: together they find the same match again after the page draws anew, or
 * once a hidden match shows. `seg` and `offset` order matches within one search.
 */
type Match = { range: Range | null; hidden: Hidden | null; key: string; dup: number; seg: number; offset: number };

/**
 * The matches of pattern in root, drawn or hidden, in reading order: into the diff's shadow roots, a
 * slot's comment where the diff shows it, and a folded section's body, hidden and marked data-fold,
 * whose matches are hidden ones that its button opens.
 */
function collect(root: Element, pattern: RegExp, hidden: readonly Hidden[], observe: (shadow: ShadowRoot) => void): Match[] {
  const anchors = new Map<Element, { start: Hidden[]; end: Hidden[] }>();
  const covers = hidden.flatMap((item) => (item.covers ? [item.covers] : []));
  for (const item of hidden) {
    const at = item.at && holds(root, item.at) ? item.at : root;
    const entry = anchors.get(at) ?? { start: [], end: [] };
    entry[at === item.at ? item.edge : "end"].push(item);
    anchors.set(at, entry);
  }
  const matches: Match[] = [];
  const seen = new Map<string, number>();
  let seg = 0;
  // The folded section being read, whose matches the page doesn't draw until its button opens it.
  let folded: Hidden | null = null;
  const add = (text: string, index: number, range: Range | null, from: Hidden | null) => {
    const key = `${index}\u0000${text}`;
    const dup = seen.get(key) ?? 0;
    seen.set(key, dup + 1);
    matches.push({ range, hidden: from, key, dup, seg, offset: index });
  };
  // The line or paragraph being read: its text nodes and where each starts in its text.
  let nodes: Text[] = [];
  let starts: number[] = [];
  let text = "";
  const at = (offset: number, end: boolean) => {
    let i = starts.length - 1;
    while (i > 0 && (end ? starts[i] >= offset : starts[i] > offset)) i -= 1;
    return { node: nodes[i], offset: offset - starts[i] };
  };
  const close = () => {
    if (text.trim() !== "") {
      for (const found of text.matchAll(pattern)) {
        const start = at(found.index, false);
        const end = at(found.index + found[0].length, true);
        if (folded) {
          add(text, found.index, null, folded);
          continue;
        }
        const range = new Range();
        range.setStart(start.node, start.offset);
        range.setEnd(end.node, end.offset);
        add(text, found.index, range, null);
      }
      seg += 1;
    }
    nodes = [];
    starts = [];
    text = "";
  };
  const virtual = (item: Hidden) => {
    close();
    // Inside a folded section, its button opens the section before the part draws the match.
    const outer = folded;
    const from = outer
      ? {
          ...item,
          reveal: () => {
            outer.reveal();
            item.reveal();
          },
        }
      : item;
    for (const line of item.texts) {
      for (const found of line.matchAll(pattern)) add(line, found.index, null, from);
      seg += 1;
    }
  };
  const walk = (node: Node) => {
    if (node.nodeType === Node.TEXT_NODE) {
      starts.push(text.length);
      nodes.push(node as Text);
      text += (node as Text).data;
      return;
    }
    if (!(node instanceof Element)) {
      node.childNodes.forEach(walk);
      return;
    }
    const fold = node.hasAttribute("data-fold") && node.hasAttribute("hidden") ? opener(node) : null;
    if ((skipped(node) && !fold) || covers.some((cover) => cover(node))) return;
    const anchor = anchors.get(node);
    anchor?.start.forEach(virtual);
    const inline = INLINE_TAGS.has(node.tagName);
    if (!inline) close();
    const outer = folded;
    if (fold) {
      folded = {
        at: node,
        edge: "end",
        texts: [],
        reveal: () => {
          outer?.reveal();
          if (fold.getAttribute("aria-expanded") === "false") fold.click();
        },
      };
    }
    if (node.shadowRoot) {
      observe(node.shadowRoot);
      node.shadowRoot.childNodes.forEach(walk);
    } else if (node instanceof HTMLSlotElement) {
      const assigned = node.assignedNodes({ flatten: true });
      (assigned.length > 0 ? assigned : [...node.childNodes]).forEach(walk);
    } else node.childNodes.forEach(walk);
    if (!inline) close();
    folded = outer;
    anchor?.end.forEach(virtual);
  };
  walk(root);
  close();
  return matches;
}

/** The highlights' names; review.css and SHADOW_CSS color them. */
const ALL = "whooper-find";
const CURRENT = "whooper-find-current";
/** The same colors inside the diff's shadow roots, which the page's CSS doesn't reach: WebKit applies the
 * page's ::highlight rules there anyway, but the spec and Chromium don't, and the marked elements need them. */
const SHADOW_CSS = `::highlight(${ALL}){background-color:var(--w-find-match);color:inherit}
::highlight(${CURRENT}){background-color:var(--w-find-current);color:var(--w-find-current-text)}
[data-find-hit]{background-color:var(--w-find-match)}
[data-find-current]{background-color:var(--w-find-current);color:var(--w-find-current-text)}`;
let shadowSheet: CSSStyleSheet | null = null;

type Registry = { set(name: string, value: unknown): void; delete(name: string): void };
/** The CSS Custom Highlight API, which colors ranges without changing the page; WebKit has it since Safari 17.2. */
const registry = (): { highlights: Registry; Highlight: new (...ranges: Range[]) => unknown } | null => {
  const highlights = (globalThis.CSS as { highlights?: Registry } | undefined)?.highlights;
  const Highlight = (globalThis as { Highlight?: new (...ranges: Range[]) => unknown }).Highlight;
  return highlights && Highlight ? { highlights, Highlight } : null;
};

/**
 * Find in the open review, ⌘F (Ctrl+F elsewhere): a bar over the review's top right that looks for
 * what the user types, in any case, through what the view reads, the diff's code and the comments
 * included, and through what it holds but doesn't draw, such as the Diff's other files and folded
 * layers, which the parts of the review add with provideHidden, and folded sections. Every match is
 * highlighted, the current one more; Enter or ⌘G goes to the next, Shift+Enter or ⇧⌘G to the
 * previous, drawing a hidden one (the Diff opens its file, the walkthrough opens its section, selects
 * its place, unfolds its layer, or shows all of the description) and scrolling it into view. ⌘F again selects the query; Esc closes the bar and puts the focus back
 * where it was. A live read keeps the current match. The bar sits over the page and changes nothing
 * in it but what a step draws, so a draft editor keeps its text, caret, and place. The other view's
 * count, such as "Diff: 12", switches to it.
 */
export function FindBar(props: { find: Find; root(): HTMLElement | undefined; other(): OtherView | null }) {
  const [open, setOpen] = createSignal(false);
  const [query, setQuery] = createSignal("");
  const [shown, setShown] = createSignal({ current: -1, total: 0 });
  // Plain state, which a refresh reads at once; Solid applies signal writes at the end of the batch.
  let text = "";
  let list: Match[] = [];
  let current = -1;
  /** What the next refreshes do until `until`: pick a match to go to, or scroll to the current one once it shows. */
  let pending: { kind: "seek" | "scroll"; until: number } | null = null;
  let returnTo: HTMLElement | null = null;
  let bar: HTMLElement | undefined;
  let input: HTMLInputElement | undefined;
  let timer: ReturnType<typeof setTimeout> | undefined;
  // The roots the observer watches; close stops watching them all.
  let observed = new WeakSet<Node>();
  const observer = typeof MutationObserver === "undefined" ? null : new MutationObserver(() => schedule());
  const marked = new Set<Element>();

  const watch = (node: Node) => {
    if (observed.has(node)) return;
    observed.add(node);
    // A section that folds or opens changes only its body's hidden attribute.
    observer?.observe(node, { childList: true, subtree: true, characterData: true, attributes: true, attributeFilter: ["hidden"] });
  };

  function unmark() {
    for (const element of marked) {
      element.removeAttribute("data-find-hit");
      element.removeAttribute("data-find-current");
    }
    marked.clear();
  }

  function paint() {
    unmark();
    const api = registry();
    const now = list[current]?.range ?? null;
    const ranges = list.flatMap((match) => (match.range && match.range !== now ? [match.range] : []));
    for (const range of [...ranges, ...(now ? [now] : [])]) {
      const root = range.startContainer.getRootNode();
      if (root instanceof ShadowRoot && typeof CSSStyleSheet === "function") {
        if (!shadowSheet) (shadowSheet = new CSSStyleSheet()).replaceSync(SHADOW_CSS);
        if (!root.adoptedStyleSheets.includes(shadowSheet)) root.adoptedStyleSheets = [...root.adoptedStyleSheets, shadowSheet];
      }
    }
    if (api) {
      api.highlights.set(ALL, new api.Highlight(...ranges));
      if (now) api.highlights.set(CURRENT, new api.Highlight(now));
      else api.highlights.delete(CURRENT);
      return;
    }
    // Without the API, the element holding each match takes the color.
    const mark = (range: Range | null, name: string) => {
      const element = range?.startContainer.parentElement;
      if (!element) return;
      element.setAttribute(name, "");
      marked.add(element);
    };
    for (const range of ranges) mark(range, "data-find-hit");
    mark(now, "data-find-current");
  }

  function unpaint() {
    const api = registry();
    api?.highlights.delete(ALL);
    api?.highlights.delete(CURRENT);
    unmark();
  }

  /** Scrolls range into view, unless it shows already, and into view in its code line's own sideways scroll. */
  function scrollTo(range: Range) {
    const element = range.startContainer.parentElement;
    if (!element) return;
    const box = range.getBoundingClientRect?.();
    const covered = bar?.getBoundingClientRect?.();
    const hidden = !box || box.height === 0 || box.top < 0 || box.bottom > window.innerHeight || (covered && box.top < covered.bottom && box.bottom > covered.top && box.right > covered.left && box.left < covered.right);
    if (hidden) {
      element.scrollIntoView?.({ block: "center", inline: "nearest" });
      return;
    }
    const column = element.closest("code")?.getBoundingClientRect?.();
    if (column && (box.left < column.left || box.right > column.right)) element.scrollIntoView?.({ block: "nearest", inline: "center" });
  }

  /** Opens the cut description, marked data-clip, that holds range below its cut, with its Show all;
   * whether it did. */
  function unclip(range: Range): boolean {
    const box = range.startContainer.parentElement?.closest("[data-clip]");
    const button = box ? opener(box) : null;
    const bottom = range.getBoundingClientRect?.().bottom;
    if (!box || !button || bottom === undefined || bottom <= box.getBoundingClientRect().bottom) return false;
    button.click();
    return true;
  }

  /** The first match the page draws at or below the top of the view, or else the first match. */
  function firstInView(): number {
    const top = props.root()?.getBoundingClientRect?.().top ?? 0;
    const drawn = list.findIndex((match) => match.range && (match.range.getBoundingClientRect?.().bottom ?? top) >= top);
    return drawn >= 0 ? drawn : 0;
  }

  /** Makes match index current: scrolls to it, or draws it first when it is hidden. */
  function go(index: number) {
    current = index;
    const match = list[index];
    setShown({ current, total: list.length });
    paint();
    if (!match) return;
    if (match.range && unclip(match.range)) {
      pending = { kind: "scroll", until: Date.now() + 3000 };
      schedule();
    } else if (match.range) {
      pending = null;
      scrollTo(match.range);
    } else {
      pending = { kind: "scroll", until: Date.now() + 3000 };
      match.hidden!.reveal();
      schedule();
    }
  }

  /** Searches again: for a new query, from the current match on; after the page changed, keeping the current match. */
  function refresh(reason: "query" | "live") {
    clearTimeout(timer);
    const root = props.root();
    const pattern = findPattern(text);
    const old = list[current] ?? null;
    const oldIndex = current;
    if (root) watch(root);
    list = root && pattern ? collect(root, pattern, props.find.sources().flatMap((source) => source()), watch) : [];
    if (pending && Date.now() > pending.until) pending = null;
    if (list.length === 0) {
      current = -1;
    } else if (reason === "query" || pending?.kind === "seek") {
      // From where the last match was, among those the page draws; the first in view for a new search.
      const from = old ? list.findIndex((match) => match.range && (match.seg > old.seg || (match.seg === old.seg && match.offset >= old.offset))) : firstInView();
      const drawn = list.findIndex((match) => match.range);
      go(from >= 0 ? from : drawn >= 0 ? drawn : 0);
      return;
    } else if (old) {
      const same = list.findIndex((match) => match.key === old.key && match.dup === old.dup);
      const alike = list.findIndex((match) => match.key === old.key);
      current = same >= 0 ? same : alike >= 0 ? alike : Math.min(oldIndex, list.length - 1);
    }
    setShown({ current, total: list.length });
    paint();
    const match = list[current];
    if (pending?.kind === "scroll" && match?.range) {
      pending = null;
      scrollTo(match.range);
    }
  }

  function schedule() {
    clearTimeout(timer);
    timer = setTimeout(() => refresh("live"), 40);
  }

  function step(by: 1 | -1) {
    if (list.length === 0) return;
    go(current < 0 ? (by > 0 ? 0 : list.length - 1) : (current + by + list.length) % list.length);
  }

  function openBar() {
    if (untrack(open)) {
      input?.focus();
      input?.select();
      return;
    }
    const focused = document.activeElement;
    returnTo = focused instanceof HTMLElement && focused !== document.body ? focused : null;
    setOpen(true);
    if (text) {
      list = [];
      current = -1;
      pending = { kind: "seek", until: Date.now() + 3000 };
      schedule();
    }
  }

  function close() {
    setOpen(false);
    clearTimeout(timer);
    observer?.disconnect();
    observed = new WeakSet();
    unpaint();
    list = [];
    current = -1;
    pending = null;
    setShown({ current: -1, total: 0 });
    if (returnTo?.isConnected) returnTo.focus({ preventScroll: true });
    returnTo = null;
  }

  onSettled(() => {
    const keys = (event: KeyboardEvent) => {
      if (!findKey(event)) return;
      const key = event.key.toLowerCase();
      if (key === "f" && !event.shiftKey) {
        event.preventDefault();
        openBar();
      } else if (key === "g" && untrack(open)) {
        event.preventDefault();
        step(event.shiftKey ? -1 : 1);
      }
    };
    // Capture, so a box's own keys don't see ⌘F first.
    document.addEventListener("keydown", keys, true);
    return () => {
      document.removeEventListener("keydown", keys, true);
      clearTimeout(timer);
      observer?.disconnect();
      unpaint();
    };
  });

  // What the parts hold but don't draw changed, such as a new comment on a file the Diff doesn't show.
  createEffect(
    () => (open() ? props.find.sources().map((source) => source()) : null),
    (hidden) => {
      if (hidden) schedule();
    },
  );

  const countText = () => {
    const { current: at, total } = shown();
    if (query() === "") return "";
    if (total === 0) return "No matches";
    return at < 0 ? `${total} ${total === 1 ? "match" : "matches"}` : `${at + 1} of ${total}`;
  };
  const other = () => {
    const view = props.other();
    const pattern = findPattern(query());
    const count = view && pattern ? view.count(pattern) : 0;
    return view && count > 0 ? { view, count } : null;
  };

  return (
    <Show when={open()}>
      <FindBox
        ref={(element) => (bar = element)}
        inputRef={(element) => (input = element)}
        value={text}
        count={countText()}
        other={other()}
        onInput={(value) => {
          text = value;
          setQuery(value);
          refresh("query");
        }}
        onStep={step}
        onClose={close}
        onOther={(view) => {
          list = [];
          current = -1;
          pending = { kind: "seek", until: Date.now() + 3000 };
          view.show();
          schedule();
        }}
      />
    </Show>
  );
}

function FindBox(props: {
  ref(element: HTMLElement): void;
  inputRef(element: HTMLInputElement): void;
  value: string;
  count: string;
  other: { view: OtherView; count: number } | null;
  onInput(value: string): void;
  onStep(by: 1 | -1): void;
  onClose(): void;
  onOther(view: OtherView): void;
}) {
  let input!: HTMLInputElement;
  onSettled(() => {
    input.focus();
    input.select();
    // Its own listener, not Solid's, which listens on the document: Esc and Enter stop here.
    const keys = (event: KeyboardEvent) => {
      if (event.isComposing) return;
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        props.onClose();
      } else if (event.key === "Enter") {
        event.preventDefault();
        event.stopPropagation();
        props.onStep(event.shiftKey ? -1 : 1);
      }
    };
    input.addEventListener("keydown", keys);
    return () => input.removeEventListener("keydown", keys);
  });
  return (
    <div class="w-find" role="search" aria-label="Find in this review" data-find-bar ref={props.ref}>
      <SearchIcon />
      <input
        class="w-find-input"
        type="text"
        aria-label="Find in this review"
        placeholder="Find in this review"
        autocomplete="off"
        spellcheck={false}
        value={props.value}
        ref={(element: HTMLInputElement) => {
          input = element;
          props.inputRef(element);
        }}
        onInput={(event) => props.onInput(event.currentTarget.value)}
      />
      <span class="w-find-count" role="status">{props.count}</span>
      <Show when={props.other}>
        {(other) => (
          <button type="button" class="walk-link w-find-other" onClick={() => props.onOther(other().view)}>
            {other().view.name}: {other().count}
          </button>
        )}
      </Show>
      <IconButton class="w-find-previous" label="Previous match (⇧⌘G)" onClick={() => props.onStep(-1)}>
        <ChevronDownIcon />
      </IconButton>
      <IconButton label="Next match (⌘G)" onClick={() => props.onStep(1)}>
        <ChevronDownIcon />
      </IconButton>
      <IconButton label="Close find (Esc)" onClick={() => props.onClose()}>
        <CloseIcon />
      </IconButton>
    </div>
  );
}
