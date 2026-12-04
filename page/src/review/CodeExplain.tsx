import { createContext, createEffect, createMemo, createSignal, For, onCleanup, Show, untrack, useContext } from "solid-js";
import type { JSX } from "@solidjs/web";
import { CloseIcon, IconButton, type FileDiffMetadata } from "@prompting-time/ui";
import type { CodeExplainRecord } from "../protocol";
import { changeSpans, lineTexts, type Region, type Scan } from "../regions";
import type { DiffLines } from "../Review";
import { readPatch } from "../patch";
import type { PageStore } from "../store";
import { Inline, shortSha } from "../text";

/**
 * Explain this code: a quiet row under each changed function's declaration in the Diff and in the
 * walkthrough's code, "? Explain header", that opens in place into a card explaining it, written by
 * whooper explain-code on the first click and saved per run, file, function, and head: what it does,
 * what this PR changed in it and why, its callers, each a link to its line, and two or three questions
 * that go to the Ask panel with the code attached. A function is a region of the outline (regions.ts)
 * the change touches, or any region of a new file; a hunk with a change outside every region, or a file
 * in a language the outline can't read, gets one row for the hunk, "Explain lines 40–58".
 */

/** One piece of code a row explains. */
export interface ExplainUnit {
  /** path and name, which keys the row's annotation. */
  key: string;
  path: string;
  /** What whooper explain-code saves it under: the outline's name, or "lines 40–58" for a hunk. */
  name: string;
  /** Its lines in the head, first and last, of those the diff draws. */
  start: number;
  end: number;
  /** The line the row sits under: the declaration's, or the hunk's first changed line. */
  line: number;
  /** Its lines' text, which a suggested question quotes, cut to QUOTED_LINES. */
  code: string;
}

/** The most lines of a function a suggested question quotes; the ask's agent reads the rest. */
const QUOTED_LINES = 30;

/** The regions a row explains: functions, classes, and tests, and in a file the PR changes, the
 * types and constants it changes. A new file's types and constants, which its folds hide, get none,
 * and so do imports, which a reader skips. */
const EXPLAINED: Region["kind"][] = ["functions", "classes", "tests"];
const IN_CHANGED_FILES: Region["kind"][] = ["types", "constants"];

/** The rows of one drawn file: each changed region's, then each hunk's whose change lies outside every region. */
export function explainUnits(path: string, file: FileDiffMetadata, scan: Scan | null): ExplainUnit[] {
  const isNew = file.type === "new";
  const texts = lineTexts(file);
  const quote = (start: number, end: number) => {
    const lines: string[] = [];
    for (let line = start; line <= end && lines.length < QUOTED_LINES; line += 1) {
      const text = texts.get(line);
      if (text !== undefined) lines.push(text);
    }
    return end - start + 1 > QUOTED_LINES ? `${lines.join("\n")}\n…` : lines.join("\n");
  };
  const regions = scan?.regions ?? [];
  const units: Omit<ExplainUnit, "key">[] = [];
  for (const region of regions) {
    const explained = EXPLAINED.includes(region.kind) ? isNew || region.added + region.removed > 0 : IN_CHANGED_FILES.includes(region.kind) && !isNew && region.added + region.removed > 0;
    if (!explained) continue;
    const name = region.names.length > 1 ? `${region.label} at lines ${region.start}–${region.end}` : region.label;
    units.push({ path, name, start: region.start, end: region.end, line: region.line, code: quote(region.start, region.end) });
  }
  const covered = (line: number) => regions.some((region) => line >= region.start && line <= region.end);
  // A new file the outline reads gets rows for its functions only: its other lines, all of them
  // added, would make one row for the whole file, under lines its folds may hide.
  for (const span of isNew && scan ? [] : changeSpans(file)) {
    // A blank line the change adds or removes needs no explaining.
    const outside = span.changed.filter((change) => change.text.trim() !== "" && !covered(change.line));
    if (outside.length === 0) continue;
    units.push({ path, name: span.end > span.start ? `lines ${span.start}–${span.end}` : `line ${span.start}`, start: span.start, end: span.end, line: outside[0].line, code: quote(span.start, span.end) });
  }
  // Two regions of one name, such as two tests with one title, each get their line.
  const named = new Map<string, number>();
  for (const unit of units) named.set(unit.name, (named.get(unit.name) ?? 0) + 1);
  return units
    .map((unit) => ((named.get(unit.name) ?? 0) > 1 ? { ...unit, name: `${unit.name} at line ${unit.line}` } : unit))
    .map((unit) => ({ ...unit, key: `${unit.path}\u0000${unit.name}` }));
}

/** What a row's card may do beyond the review: send a question to the Ask panel, and show lines in the Diff. */
export interface ExplainScopeValue {
  /** Opens the Ask panel on a new question about quote, and sends it. */
  ask?: (question: string, quote: { text: string; from: string }) => void;
  /** Shows lines of a file the diff draws: in the Diff, opening it from the walkthrough. */
  open?: (lines: DiffLines) => void;
}

const Scope = createContext<ExplainScopeValue>({});

/** Gives the rows inside it what value holds, over what an outer scope gives. */
export function ExplainScope(props: { value: ExplainScopeValue; children: JSX.Element }) {
  const outer = useContext(Scope);
  return <Scope value={{ ...outer, ...props.value }}>{props.children}</Scope>;
}

/** The rows on the page, so E can open the one around the code the user selected. */
const rows = new Set<{ path: string; start: number; end: number; open: () => void; element: () => HTMLElement | undefined }>();

/**
 * Opens the row of the code around line `line` of path, the one on screen when two are, and starts
 * its explanation; false when no row covers that line.
 */
export function explainAt(path: string, line: number): boolean {
  const all = [...rows].filter((row) => row.path === path && line >= row.start && line <= row.end);
  const shown = all.find((row) => row.element()?.checkVisibility?.() ?? true) ?? all[0];
  if (!shown) return false;
  shown.open();
  return true;
}

/** Whether a row covers line `line` of path. */
export const canExplainAt = (path: string, line: number) => [...rows].some((row) => row.path === path && line >= row.start && line <= row.end);

// The last patch parsed for inPatch, which the rows of one review share.
let parsed: { patch: string; files: readonly FileDiffMetadata[] } | null = null;

/** Whether line `line` of the file at path is one the review's diff draws, in a hunk. */
function inPatch(patch: string, path: string, line: number) {
  if (parsed?.patch !== patch) parsed = { patch, files: readPatch(patch).files.map((f) => f.diff) };
  const file = parsed.files.find((f) => f.name === path);
  return !!file && file.hunks.some((hunk) => line >= hunk.additionStart && line < hunk.additionStart + hunk.additionCount);
}

const message = (error: unknown) => (error instanceof Error ? error.message : String(error));
const TAG = "whooper-explain-code: ";

/** The row, and its card when open, for one unit: what a Diff's annotation draws. */
export function ExplainRow(props: { store: PageStore; unit: ExplainUnit }) {
  const scope = useContext(Scope);
  const [open, setOpen] = createSignal(false);
  // From the click until the record says it runs, and a refusal before it saved one.
  const [starting, setStarting] = createSignal(false);
  const [refused, setRefused] = createSignal<string | null>(null);
  let box: HTMLDivElement | undefined;
  let lens: HTMLButtonElement | undefined;
  const record = createMemo((): CodeExplainRecord | null => {
    const all = props.store.state.review?.code_explains ?? [];
    return [...all].reverse().find((r) => r.path === props.unit.path && r.name === props.unit.name) ?? null;
  });
  const status = () => record()?.status ?? null;
  const running = () => starting() || status() === "explaining";

  async function start() {
    setRefused(null);
    setStarting(true);
    try {
      await props.store.explainCode(props.unit.path, props.unit.name, props.unit.start, props.unit.end);
    } catch (e) {
      // The record says why once whooper explain-code saved one; a refusal before that says it here.
      setRefused(message(e).replace(TAG, ""));
    } finally {
      setStarting(false);
    }
  }
  async function stop() {
    try {
      await props.store.stopExplainCode(props.unit.path, props.unit.name);
      setStarting(false);
    } catch (e) {
      setRefused(message(e).replace(TAG, ""));
    }
  }
  /** Opens the card, and explains the code when nothing saved explains it yet. */
  function show() {
    setOpen(true);
    if (!untrack(record) && !untrack(running)) void start();
  }
  function toggle() {
    if (untrack(open)) setOpen(false);
    else show();
  }
  const unit = untrack(() => props.unit);
  const entry = { path: unit.path, start: unit.start, end: unit.end, open: () => (show(), requestAnimationFrame(() => box?.querySelector<HTMLElement>(".code-explain-card")?.focus())), element: () => box };
  rows.add(entry);
  onCleanup(() => rows.delete(entry));

  // Seconds since the explanation started, while it runs.
  const [now, setNow] = createSignal(Date.now());
  createEffect(running, (on) => {
    if (!on) return;
    setNow(Date.now());
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  });
  const [clicked, setClicked] = createSignal(Date.now());
  createEffect(starting, (on) => {
    if (on) setClicked(Date.now());
  });
  const seconds = () => {
    const since = record()?.status === "explaining" && record()?.started_at ? Date.parse(record()!.started_at!) : clicked();
    return Math.max(0, Math.round((now() - since) / 1000));
  };

  const review = () => props.store.state.review;
  const headMoved = () => {
    const head = record()?.head;
    const prHead = props.store.entry()?.pr_head_sha;
    return !!head && !!prHead && prHead !== head;
  };
  function goTo(path: string, line: number) {
    if (scope.open && inPatch(review()?.patch ?? "", path, line)) scope.open({ path, start: line, end: line });
    else {
      const now = review();
      if (now?.head_sha) void props.store.openUrl(`https://github.com/${now.repo}/blob/${now.head_sha}/${path}#L${line}`);
    }
  }
  const from = () => `${props.unit.path}:${props.unit.line}`;
  const close = () => {
    setOpen(false);
    lens?.focus();
  };

  return (
    <div class="code-explain" data-open={open() ? "" : undefined} ref={(element: HTMLDivElement) => { box = element; }}>
      <button
        type="button"
        class="code-explain-lens"
        aria-expanded={open() ? "true" : "false"}
        ref={(element: HTMLButtonElement) => { lens = element; }}
        onClick={toggle}
      >
        <span class="code-explain-mark" aria-hidden="true">?</span>
        <span>
          Explain <code>{props.unit.name}</code>
        </span>
        <Show when={!open() && status() === "explained"}>
          <span class="code-explain-dim"> · saved</span>
        </Show>
        <Show when={!open() && running()}>
          <span class="code-explain-dim"> · explaining…</span>
        </Show>
      </button>
      <Show when={open()}>
        <section
          class="code-explain-card"
          tabindex="-1"
          aria-label={`What ${props.unit.name} does`}
          onKeyDown={(event: KeyboardEvent) => {
            if (event.key !== "Escape" || event.defaultPrevented) return;
            event.preventDefault();
            event.stopPropagation();
            close();
          }}
        >
          <header class="code-explain-head">
            <span class="code-explain-title">
              What <code>{props.unit.name}</code> does
            </span>
            <IconButton class="code-explain-close" label="Close the explanation (Esc)" onClick={close}>
              <CloseIcon />
            </IconButton>
          </header>
          <Show
            when={!running() && record()?.status === "explained" ? record()!.explanation : null}
            fallback={
              <Show
                when={running()}
                fallback={
                  <div class="agent-job-line" role="status">
                    <span>
                      {/* The record's words win over the command's, which say the same with its name. */}
                      {status() === "stopped"
                        ? "Stopped before it finished; nothing was saved."
                        : status() === "failed"
                          ? `Couldn't explain ${props.unit.name}: ${record()?.error ?? "the agent gave no answer."}`
                          : status() === "interrupted"
                            ? "The explanation was interrupted before it finished."
                            : refused()
                              ? `Couldn't explain ${props.unit.name}: ${refused()}`
                              : `Explain what ${props.unit.name} does, what this PR changed in it, and who calls it.`}
                    </span>
                    <button type="button" class="walk-link" onClick={() => void start()}>
                      {status() || refused() ? "Try again" : "Explain"}
                    </button>
                  </div>
                }
              >
                <div class="agent-job-line" role="status" aria-busy="true">
                  <span>
                    Explaining <code>{props.unit.name}</code>… {seconds()} s
                  </span>
                  <button type="button" class="walk-link" onClick={() => void stop()}>
                    Stop
                  </button>
                </div>
                <Show when={(record()?.steps ?? []).length > 0}>
                  <ul class="agent-job-steps" aria-label="What the agent did so far">
                    <For each={(record()?.steps ?? []).slice(-3)}>{(step) => <li>{step}</li>}</For>
                  </ul>
                </Show>
              </Show>
            }
          >
            {(explanation) => (
              <div class="code-explain-body">
                <p class="walk-eyebrow">What it does</p>
                <p>
                  <Inline text={explanation().does} />
                </p>
                <Show when={explanation().changed}>
                  {(changed) => (
                    <>
                      <p class="walk-eyebrow">What this PR changed</p>
                      <p>
                        <Inline text={changed()} />
                      </p>
                    </>
                  )}
                </Show>
                <p class="walk-eyebrow">Callers and effects</p>
                <Show when={explanation().callers.length > 0} fallback={<p class="code-explain-dim">Nothing calls it yet, as far as the agent found.</p>}>
                  <ul class="code-explain-callers">
                    <For each={explanation().callers}>
                      {(caller) => (
                        <li>
                          <code class="walk-code">{caller.name}</code>{" "}
                          <button type="button" class="walk-link" onClick={() => goTo(caller.path, caller.line)}>
                            {caller.path.split("/").at(-1)}:{caller.line}
                            {inPatch(review()?.patch ?? "", caller.path, caller.line) && scope.open ? "" : " on GitHub"}
                          </button>{" "}
                          <Inline text={caller.effect} />
                        </li>
                      )}
                    </For>
                  </ul>
                </Show>
                <Show when={scope.ask && explanation().questions.length > 0}>
                  <p class="walk-eyebrow">Ask a follow-up</p>
                  <ul class="code-explain-questions">
                    <For each={explanation().questions}>
                      {(question) => (
                        <li>
                          <button type="button" class="code-explain-question" onClick={() => scope.ask!(question, { text: props.unit.code, from: from() })}>
                            <Inline text={question} />
                          </button>
                        </li>
                      )}
                    </For>
                  </ul>
                </Show>
                <p class="code-explain-dim code-explain-foot">
                  Explained at {shortSha(record()!.head) ?? "the review's head"}
                  <Show when={headMoved()}>. The PR has new commits since</Show>.
                </p>
              </div>
            )}
          </Show>
        </section>
      </Show>
    </div>
  );
}
