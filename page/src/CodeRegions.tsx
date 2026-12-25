import { createEffect, createMemo, createSignal, For, onCleanup, Show } from "solid-js";
import { diffLineSelector, type DiffFold, type DiffHighlight, type DiffTarget, type DiffToken, type DiffTokens, type FileDiffMetadata } from "solid-ditto";
import { COMPACT_DIFF_CSS } from "./diffCss";
import { provideHidden, type Hidden } from "./review/find";
import { languageOf, scanFile, lineTexts, type Helper, type Name, type Region, type Scan } from "./regions";
import { plural } from "./text";
import { explainUnits, type ExplainUnit } from "./review/CodeExplain";

/** Imports and type declarations of at least FOLD_MIN lines fold to their first line at first: code a reader skips. */
const FOLDS: Region["kind"][] = ["imports", "types"];
const FOLD_MIN = 3;
/** The outline leaves out functions shorter than SHORT lines until "N short functions" shows them. */
const SHORT = 8;
/** How many of the file's functions get a color: the ones the diff's code names most. */
const COLORS = 3;
/** Each color's highlight name, which the Diff's css styles: an underline in --w-helper-1 to --w-helper-3. */
const colorName = (index: number) => `wooper-helper-${index + 1}`;
const colorVar = (index: number) => `var(--w-helper-${index + 1})`;
const ACTIVE = "wooper-helper-picked";

const isShort = (region: Region) => region.kind === "functions" && region.end - region.start + 1 < SHORT;
const linesOf = (region: Region) => region.end - region.start + 1;

/** A region's words in the outline: a function by its name, the rest with their kind, such as "Imports" or "Types · 4". */
function outlineName(region: Region): string {
  if (region.kind === "imports") return "Imports";
  if (region.names.length > 1) return `${region.label} · ${region.names.length}`;
  return region.label;
}

/** What a folded region's first line ends with: how many lines it hides and what they are. */
const foldLabel = (region: Region) => `▸ ${plural(linesOf(region) - 1, "more line")} · ${region.kind === "imports" ? "Imports" : region.names.length > 1 ? `${region.names.length} types` : outlineName(region)}`;

/** The new line a code row of the diff sits at, as selection.ts reads it, or null for a removed line or any other element. */
function newLineOf(element: Element): number | null {
  if (!element.hasAttribute("data-line") || element.getAttribute("data-line-type") === "change-deletion") return null;
  const left = element.closest("[data-deletions]") !== null;
  return Number(left ? element.getAttribute("data-alt-line") : element.getAttribute("data-line"));
}

/**
 * Regions of the code one Diff draws, from the highlighter's scopes: an outline of the file above the
 * code, with imports and long type declarations folded to their first line and thin lines between
 * regions, and the functions the file defines and the code names most, up to three, each in a color
 * that its definition's and uses' line numbers and underlined names share. A click on a name of any
 * function the file defines picks it: its definition and uses get a tint, and the bar lists their
 * lines as links; Esc clears it. A region the change touched in a changed file, or that holds a line
 * in `keep`, such as a draft comment's, never folds. The find bar sees a folded region's lines, and
 * opens it to show a match.
 *
 * `file` is the file the Diff draws, after any excerpt; `target` the block's own lines to scroll
 * to, which a jump from the bar replaces until it changes. Its `css`, for the Diff's prop, starts with
 * COMPACT_DIFF_CSS, and its `onTokens` goes to the Diff's: the regions come from the tokens the Diff's
 * own highlight makes, so a file is coloured once, and only once the Diff draws it.
 */
export function createCodeRegions(props: {
  path: () => string;
  file: () => FileDiffMetadata | null;
  keep: () => readonly number[];
  target: () => DiffTarget | null;
  root: () => HTMLElement | undefined;
}) {
  // The last scan, with its file's path: while a new file's scan runs, the block shows the last scan
  // of the same path, as after Show more lines, whose lines keep their numbers, but none of another file's.
  const [scanned, setScanned] = createSignal<{ path: string; scan: Scan | null } | null>(null);
  const scan = () => {
    const now = scanned();
    return now && now.path === props.path() ? now.scan : null;
  };
  /** What the Diff's last highlight made of the lines it draws. */
  const [tokens, setTokens] = createSignal<DiffTokens | null>(null);
  // The file, worked out once a scan or a fold needs it: an excerpt reads its file's lines again, and
  // a walkthrough of 200 files has as many blocks, most of them not drawn yet.
  const file = createMemo(() => props.file(), { lazy: true });
  createEffect(
    () => {
      const path = props.path();
      const drawn = tokens();
      // A language with regions waits for the Diff's tokens, so a block not drawn reads no file.
      return { path, tokens: drawn, file: drawn || !languageOf(path) ? file() : undefined };
    },
    ({ file, path, tokens }) => {
      if (file === undefined) return;
      if (!file) {
        setScanned(null);
        return;
      }
      // A language without regions needs no tokens, so Explain this code's rows come with the first draw.
      // Its scan stays the same object as the Diff's tokens come again: a new one made new folds and
      // separators, the Diff drew again, and a file Pierre colours anew on each draw, such as a
      // .dockerignore, sent new tokens, without end, which hung the page.
      if (!languageOf(path)) {
        setScanned((now) => (now?.path === path && now.scan === null ? now : { path, scan: null }));
        return;
      }
      if (!tokens) return;
      let live = true;
      // A failed scan draws the code without regions; tokens that lack a line of the file, which the
      // Diff has yet to highlight again, keep the last scan.
      void scanFile(file, path, tokens).then(
        (found) => {
          if (live && found !== undefined) setScanned({ path, scan: found });
        },
        () => {
          if (live) setScanned({ path, scan: null });
        },
      );
      return () => {
        live = false;
      };
    },
  );
  const regions = () => scan()?.regions ?? [];
  // The rows of Explain this code, once the scan of this file ended, so they don't move as it does.
  const units = createMemo((): ExplainUnit[] => {
    const now = scanned();
    if (!now || now.path !== props.path()) return [];
    const drawn = file();
    return drawn ? explainUnits(props.path(), drawn, now.scan) : [];
  });
  const isNew = () => file()?.type === "new";

  // Folds.
  const [opened, setOpened] = createSignal<ReadonlySet<number>>(new Set());
  const foldable = (region: Region) =>
    FOLDS.includes(region.kind) && linesOf(region) >= FOLD_MIN && (isNew() || region.added + region.removed === 0) && !props.keep().some((line) => line > region.start && line <= region.end) && !overlapsTarget(region);
  const overlapsTarget = (region: Region) => {
    const target = props.target();
    return !!target && !target.old && target.start <= region.end && target.end > region.start;
  };
  const isFolded = (region: Region) => foldable(region) && !opened().has(region.start);
  const toggle = (start: number) =>
    setOpened((now) => {
      const next = new Set(now);
      if (next.has(start)) next.delete(start);
      else next.add(start);
      return next;
    });
  const folds = createMemo((): DiffFold[] =>
    regions()
      .filter(foldable)
      .map((region) => ({ start: region.start, end: region.end, label: isFolded(region) ? foldLabel(region) : "▾ Fold", open: !isFolded(region) })),
  );
  const separators = createMemo(() => regions().filter((region, index) => index > 0 || region.start > 1).map((region) => region.start));

  // Jumps from the bar: the block's own target until a jump, and again once the block's target changes.
  const [jump, setJump] = createSignal<DiffTarget | null>(null);
  createEffect(props.target, () => {
    setJump(null);
  });
  const goTo = (target: DiffTarget) => {
    const folded = regions().find((region) => !target.old && isFolded(region) && target.start > region.start && target.start <= region.end);
    if (folded) toggle(folded.start);
    // A new object, so the Diff scrolls again to the same lines.
    setJump({ ...target });
  };

  // Helpers.
  const helpers = () => scan()?.helpers ?? [];
  // sort keeps the file's order among functions named as often.
  const colored = createMemo(() =>
    helpers()
      .filter((helper) => helper.uses.length > 0)
      .sort((a, b) => b.uses.length - a.uses.length)
      .slice(0, COLORS),
  );
  const colorOf = (helper: Helper) => {
    const index = colored().indexOf(helper);
    return index === -1 ? null : colorVar(index);
  };
  const [picked, setPicked] = createSignal<string | null>(null);
  const pickedHelper = () => helpers().find((helper) => helper.name === picked()) ?? null;
  const names = (helper: Helper) => [...(helper.definition ? [helper.definition] : []), ...helper.uses];
  const pick = (name: string) => setPicked((now) => (now === name ? null : name));
  // Esc clears the pick, on the window, so a find bar's or a comment box's own Esc, which stops it or prevents its default, goes first.
  const escape = (event: KeyboardEvent) => {
    if (event.key === "Escape" && !event.defaultPrevented && picked() !== null) setPicked(null);
  };
  window.addEventListener("keydown", escape);
  onCleanup(() => window.removeEventListener("keydown", escape));

  const highlights = createMemo((): DiffHighlight[] => {
    const now = pickedHelper();
    return [
      ...colored().flatMap((helper, index) => (helper === now ? [] : names(helper).map((name) => ({ name: colorName(index), ...name })))),
      ...(now ? names(now).map((name) => ({ name: ACTIVE, ...name })) : []),
    ];
  });
  const onTokenClick = (token: DiffToken) => {
    const hit = helpers().find((helper) => names(helper).some((name) => name.old === token.old && name.line === token.line && name.start < token.end && name.end > token.start));
    if (hit) pick(hit.name);
  };

  const numbers = (lines: readonly number[], old = false) => lines.map((line) => diffLineSelector(line, { old, part: "number" }));
  const code = (lines: readonly number[], old = false) => lines.map((line) => diffLineSelector(line, { old }));
  const regionLines = (region: Region) => Array.from({ length: linesOf(region) }, (_, i) => region.start + i);
  const css = createMemo(() => {
    const rules: string[] = [COMPACT_DIFF_CSS];
    const rule = (selectors: string[], body: string) => selectors.length > 0 && rules.push(`${selectors.join(",")}{${body}}`);
    // Later rules win: the colored functions from the least named, so the most named keeps its color on a line both name.
    for (const helper of [...colored()].reverse()) {
      const color = colorOf(helper)!;
      const news = helper.uses.filter((name) => !name.old).map((name) => name.line);
      const olds = helper.uses.filter((name) => name.old).map((name) => name.line);
      rule([...numbers(regionLines(helper.region)), ...numbers(news), ...numbers(olds, true)], `box-shadow:inset -3px 0 0 ${color}`);
    }
    colored().forEach((_, index) => rules.push(`::highlight(${colorName(index)}){text-decoration:underline 2px ${colorVar(index)};text-underline-offset:3px}`));
    const now = pickedHelper();
    if (now) {
      const color = colorOf(now) ?? "var(--s-text-muted)";
      const news = [...regionLines(now.region), ...now.uses.filter((name) => !name.old).map((name) => name.line)];
      const olds = now.uses.filter((name) => name.old).map((name) => name.line);
      rule([...code(news), ...code(olds, true)], `background-image:linear-gradient(color-mix(in oklch,${color} 10%,transparent),color-mix(in oklch,${color} 10%,transparent))`);
      rule([...numbers(news), ...numbers(olds, true)], `box-shadow:inset -3px 0 0 ${color}`);
      rules.push(`::highlight(${ACTIVE}){text-decoration:underline 2px ${color};text-underline-offset:3px;background-color:color-mix(in oklch,${color} 22%,transparent)}`);
    }
    return rules.join("\n");
  });

  // The find bar reads a folded region's hidden lines from here, as if just below its first line, and skips their rows in the diff.
  provideHidden((): Hidden[] => {
    const folded = regions().filter(isFolded);
    const drawn = folded.length > 0 ? file() : null;
    if (!drawn) return [];
    const texts = lineTexts(drawn);
    const shadow = props.root()?.querySelector("diffs-container")?.shadowRoot ?? null;
    return folded.map((region) => ({
      at: shadow?.querySelector(diffLineSelector(region.start)) ?? props.root(),
      edge: "end",
      texts: regionLines(region).slice(1).flatMap((line) => texts.get(line) ?? []),
      reveal: () => toggle(region.start),
      // Only this diff's rows: other files' diffs on the page have lines of the same numbers.
      covers: (element: Element) => {
        if (!shadow || element.getRootNode() !== shadow) return false;
        const line = newLineOf(element);
        return line !== null && line > region.start && line <= region.end;
      },
    }));
  });

  // The bar above the code.
  const [showShort, setShowShort] = createSignal(false);
  // A block that shows another file, as the Diff's card does, starts that file afresh.
  createEffect(props.path, () => {
    setOpened(new Set<number>());
    setPicked(null);
    setShowShort(false);
    setJump(null);
  });
  const outline = () => regions().filter((region) => showShort() || !isShort(region));
  const shortCount = () => regions().filter(isShort).length;
  const nameLink = (name: Name) => (
    <button type="button" class="w-regions-link" onClick={() => goTo({ start: name.line, end: name.line, old: name.old })}>
      {name.old ? `−${name.line}` : name.line}
    </button>
  );

  function Bar() {
    return (
      <Show when={regions().length > 1 || colored().length > 0}>
        <div class="w-regions" role="group" aria-label={`Outline of ${props.path().split("/").at(-1)}`}>
          <Show when={regions().length > 1}>
            <p class="w-regions-row">
              <span class="w-regions-head">Outline</span>
              <For each={outline()}>
                {(region) => (
                  <button
                    type="button"
                    class="w-regions-chip"
                    onClick={() => {
                      // A folded region's name opens it.
                      if (isFolded(region)) toggle(region.start);
                      goTo({ start: region.start, end: region.start });
                    }}
                  >
                    {outlineName(region)}
                    <Show when={region.kind === "functions" || region.kind === "tests" || region.kind === "classes"}>
                      {" "}<span class="w-regions-dim">{linesOf(region)}</span>
                    </Show>
                    <Show when={isFolded(region)}>
                      {" "}<span class="w-regions-dim">· folded</span>
                    </Show>
                    <Show when={!isNew() && region.added + region.removed > 0}>
                      {" "}<span class="w-regions-dim">· {[region.added > 0 ? `+${region.added}` : "", region.removed > 0 ? `−${region.removed}` : ""].filter(Boolean).join(" ")}</span>
                    </Show>
                  </button>
                )}
              </For>
              <Show when={shortCount() > 0}>
                <button type="button" class="w-regions-chip w-regions-dim" aria-expanded={showShort() ? "true" : "false"} onClick={() => setShowShort((now) => !now)}>
                  {showShort() ? "Hide short functions" : plural(shortCount(), "short function")}
                </button>
              </Show>
            </p>
          </Show>
          <Show when={colored().length > 0}>
            <p class="w-regions-row">
              <span class="w-regions-head">Named most</span>
              <For each={colored()}>
                {(helper) => (
                  <button type="button" class="w-regions-chip" aria-pressed={picked() === helper.name ? "true" : "false"} onClick={() => pick(helper.name)}>
                    <i class="w-regions-swatch" style={{ background: colorOf(helper)! }} />
                    <code>{helper.name}</code>
                    {" "}<span class="w-regions-dim">· {plural(helper.uses.length, "use")}</span>
                  </button>
                )}
              </For>
              <Show when={!picked()}>
                <span class="w-regions-dim">Click a function's name in the code to find its uses</span>
              </Show>
            </p>
          </Show>
          <Show when={pickedHelper()}>
            {(helper) => (
              <p class="w-regions-row" role="status">
                <code>{helper().name}</code>
                <Show when={helper().definition} fallback={<> starts above line {nameLink({ line: helper().region.start, old: false, start: 0, end: 0 })}</>}>
                  {(definition) => <> defined at {nameLink(definition())}</>}
                </Show>
                <Show when={helper().uses.length > 0} fallback={<>{" "}<span class="w-regions-dim">· nothing else here names it</span></>}>
                  {" "}· used at <For each={helper().uses}>{(name) => nameLink(name)}</For>
                </Show>
                <button type="button" class="w-regions-link" onClick={() => setPicked(null)}>
                  Clear (Esc)
                </button>
              </p>
            )}
          </Show>
        </div>
      </Show>
    );
  }

  return {
    Bar,
    /** Explain this code's rows, each under its line, by key. */
    explainLines: () => units().map((unit) => ({ line: unit.line, key: unit.key })),
    explainUnit: (key: string) => units().find((unit) => unit.key === key) ?? null,
    css,
    separators,
    folds,
    onFoldClick: toggle,
    highlights,
    onTokenClick,
    /** For the Diff's onTokens. */
    onTokens: (next: DiffTokens) => setTokens(next),
    target: () => jump() ?? props.target(),
  };
}
