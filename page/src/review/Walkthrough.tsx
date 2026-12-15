import { createEffect, createMemo, createSignal, For, onSettled, Show, snapshot, untrack } from "solid-js";
import { Button, CheckIcon, ChevronsLeftIcon, ChevronsRightIcon, CloseIcon, Diff, excerptFile, IconButton, Markdown, parsePatchFiles, type DiffLineAnnotation, type DiffMark, type DiffTarget, type FileDiffMetadata, type LineRange } from "solid-ditto";
import type { JSX } from "@solidjs/web";
import type { LineRange as CodeRange, Finding, Overview, Review } from "../protocol";
import { draftFindings, leftOutByWhooper, type PageStore } from "../store";
import { DraftThread } from "../DraftThread";
import { ChangedTag, changedSince, type SinceTarget } from "../SinceImpact";
import { createCodeRegions } from "../CodeRegions";
import { ExplainRow } from "./CodeExplain";
import { createMoreLines, MoreLinesBar } from "../MoreLines";
import { excerptWindows } from "../lineWindows";
import { createFeedback, FeedbackLine } from "../feedback";
import { overlayOpen, typing } from "../keys";
import { GlossaryProvider, Inline, plural, TITLE } from "../text";
import { PostedMessage, postedReview } from "../PostedMessage";
import { createNarrowFold } from "../narrowFold";
import type { DiffLines } from "../Review";
import { createSameMemo } from "../same";
import { ConnectionsSummary } from "./Connections";
import { DecideBar } from "./DecideBar";
import { CaptureLine } from "./Capture";
import { ExamplesLine } from "./Examples";
import { AboutBody, aboutGist, aboutIsOld, aboutOf, aboutShows, ExplainRun, NO_EXPLAINER } from "./Explainer";
import { FlowDiagram } from "./FlowDiagram";
import type { ReviewMemory } from "./memory";
import { OverviewProblems } from "./OverviewProblems";
import { PlaceText } from "./PlaceText";
import { PlacesRewrite } from "./PlacesRewrite";
import { DescriptionText, FoldSection } from "./Sections";
import { StackMap, stackEntries } from "./StackMap";
import { addressedText, YourComments, yourComments } from "./YourComments";
import { gapsAt, PlaceGaps, TestGapsBlock, type PlaceGapLines } from "./TestGaps";
import { viewHasData, viewName, type FullViewId, type ReviewViews } from "./views";
import { provideHidden } from "./find";
import { pendingOn, PendingDraft, useDraftView } from "./answerDrafts";
import { draftText, excerptLines, placeTexts, plain, UNDO_WORDS } from "./findText";

/** The title of the section with the undo and can-break lines, which the navigator names too. */
const RISK_TITLE = "Undo · Can break";
/** The title of the section that explains the PR in plain words, which opens the walkthrough. */
const EXPLAINER_TITLE = "About this PR";

/** The walkthrough's width, in rem, below which its navigator folds to its rail: the navigator's 16rem
 * beside a 36rem column, about the 70 characters of prose the column holds. */
const NARROW_WALKTHROUGH_REM = 52;
/** The width, in rem, of Places to look below which its list of places stacks above the selected
 * place: the list's 17rem beside about 27rem of the place's code. */
const NARROW_PLACES_REM = 44;

type Place = Overview["places"][number];
type Layer = Overview["layers"][number];

type Props = {
  store: PageStore;
  memory: ReviewMemory;
  views: ReviewViews;
  /** The verdict banner and the since notice, which head the walkthrough. */
  top: JSX.Element;
  /**
   * Whether the walkthrough shows: false while a view shows in full in its place, such as the map of
   * how the changed code connects, which keeps the walkthrough as it was to come back to. j and k
   * step only while it shows.
   */
  active: boolean;
  /** Whether the user may decide here: the newest version, not yet submitted. */
  canDecide: boolean;
  onShowDiff(): void;
  /** Shows the Diff at a place's lines, from its code in Places to look. */
  onOpenInDiff(lines: DiffLines): void;
  /** Shows the Diff at a draft from an Ask answer whose line no layer shows, keeping where the
   * walkthrough is to come back to. */
  onDraftInDiff?(lines: DiffLines): void;
  /** Shows view `id` in full in the walkthrough's place. */
  onOpenView(id: FullViewId): void;
  /** What a count of the new-commits line asked to show, a place, draft comment, or layer, until the
   * walkthrough shows it and calls onJumped. */
  jump?: SinceTarget | null;
  onJumped?(): void;
  /** Where to open, read once as the walkthrough draws: where it was when it last left for the Diff. */
  resume?: WalkSpot | null;
  /** Takes the function that reads where the walkthrough is now, for `resume` when it shows again. */
  keepSpot?(read: () => WalkSpot): void;
};

/** Where the user was in the walkthrough: the layers they opened after reading or skipping them, the
 * place selected in Places to look, and the scroll, as the section at the top and how far into it,
 * or else the scroll in pixels when no section is at the top. */
export type WalkSpot = { reopened: string[]; current: number; anchor: number; offset: number; scrollTop: number };

/** What a scroll position is kept against: the sections, layers, and code excerpts, in page order. */
const SPOT_ANCHORS = "[data-part], [data-layer], [data-path]";
/** How many frames the walkthrough keeps its section at the top while its diffs draw after it opens,
 * about half a second, unless the user scrolls first. */
const RESUME_FRAMES = 30;

/** A place to look with its number, as the list, the navigator, and the gutter call it. */
type PlaceEntry = { place: Place; number: number };
/** One file of a layer: its patch file, the lines the layer shows, and the places to look in them. */
type LayerFile = { path: string; file: FileDiffMetadata | null; ranges: LineRange[]; places: PlaceEntry[] };
type LayerEntry = { layer: Layer; number: number; files: LayerFile[] };
/** A draft comment carries only its ID: its card reads what it says and whether it is included from the store. */
type Note = { kind: "place"; entry: PlaceEntry } | { kind: "draft"; id: string } | { kind: "pending"; n: number } | { kind: "call"; text: string } | { kind: "more"; from: number } | { kind: "explain"; key: string };

/** A stable key for a note under a line of the code, which keeps its card through the diff's rebuilds. */
const noteKey = (annotation: DiffLineAnnotation<Note>) => {
  const note = annotation.metadata;
  if (note.kind === "place") return `place:${note.entry.place.id}`;
  if (note.kind === "call") return `call:${annotation.lineNumber}:${note.text}`;
  if (note.kind === "more") return `more:${note.from}`;
  if (note.kind === "explain") return `explain:${note.key}`;
  if (note.kind === "pending") return `pending:${note.n}:${annotation.side}:${annotation.lineNumber}`;
  return `draft:${note.id}`;
};

const HINT: Record<Layer["read_hint"], string> = { read: "read closely", skim: "skim", skip: "skip" };
const EVIDENCE: Record<Place["evidence"]["kind"], string> = { ran: "Ran it", read: "Read, not run", searched: "Searched the repo" };
const rangeText = (range: CodeRange) => `${range.path.split("/").at(-1)}:${range.start_line}${range.end_line > range.start_line ? `–${range.end_line}` : ""}`;
const overlaps = (range: CodeRange, other: CodeRange) => range.path === other.path && range.start_line <= other.end_line && range.end_line >= other.start_line;
/** The file of a parsed patch at path, in the head or at the merge base. */
const fileAt = (files: readonly FileDiffMetadata[], path: string) => files.find((file) => file.name === path || file.prevName === path) ?? null;

/** An annotation of a place's code: Explain this code's row, by its unit's key; the bar of hidden lines,
 * by the line after them; or a pending draft from an Ask answer, by its number. */
type CodeNote = string | number | { pending: number };

/**
 * A place's lines with up to 3 lines around them, as the Diff marks them, under its card in Places to
 * look: from places.patch, which has the 3 lines around a place even where diff.patch's hunk ends, or
 * from diff.patch for a review from before Whooper saved it.
 */
function PlaceCode(props: { store: PageStore; id: string; entry: PlaceEntry; file: FileDiffMetadata | null; context: number; onOpenInDiff(): void }) {
  const place = () => props.entry.place;
  const lines = () => [{ start: place().start_line, end: place().end_line }];
  const marks = (): DiffMark[] => [{ id: place().id, label: String(props.entry.number), start: place().start_line, end: place().end_line }];
  let box: HTMLDivElement | undefined;
  const more = createMoreLines({
    store: props.store,
    path: () => place().path,
    file: () => props.file,
    start: (file) => excerptWindows(file, lines()),
    // The same props.context for the life of the code: its file comes from one patch.
    context: untrack(() => props.context),
    root: () => box,
  });
  const shownLines = () => (more.file() ? more.windows() : lines());
  const regions = createCodeRegions({
    path: () => place().path,
    // The lines the Diff draws, which its excerpt cuts from the file.
    file: () => {
      const file = more.file() ?? props.file;
      return file && excerptFile(file, shownLines());
    },
    keep: () => Array.from({ length: place().end_line - place().start_line + 1 }, (_, i) => place().start_line + i),
    target: () => null,
    root: () => box,
  });
  // The bars of hidden lines, by the line after them, Explain this code's rows, by their unit's key,
  // and the pending drafts from an Ask answer on the place's lines, by their number.
  const side = () => (props.file?.type === "deleted" ? "LEFT" : "RIGHT");
  const between = createSameMemo((): DiffLineAnnotation<CodeNote>[] => [
    ...regions.explainLines().map(({ line, key }): DiffLineAnnotation<CodeNote> => ({ side: "additions", lineNumber: line, metadata: key })),
    ...more.between().map((gap): DiffLineAnnotation<CodeNote> => ({ side: "additions", lineNumber: gap.from - 1, metadata: gap.from })),
    ...pendingOn(props.store, place().path)
      .filter((d) => d.side === side() && d.line >= place().start_line && d.line <= place().end_line)
      .map((d): DiffLineAnnotation<CodeNote> => ({ side: d.side === "LEFT" ? "deletions" : "additions", lineNumber: d.line, metadata: { pending: d.n } })),
  ]);
  return (
    <div class="place-code" id={props.id} data-path={place().path} tabindex="-1" ref={(element: HTMLDivElement) => { box = element; }}>
      <p class="place-code-head">
        <code>{place().path}:{place().start_line}{place().end_line > place().start_line ? `–${place().end_line}` : ""}</code>
        <button type="button" class="walk-link" onClick={() => props.onOpenInDiff()}>Open in Diff</button>
      </p>
      <Show when={props.file} fallback={<p class="walk-note">{place().path} isn't in the review's diff.</p>}>
        {(file) => (
          <>
            <regions.Bar />
            <Show when={more.top()}>{(gap) => <MoreLinesBar more={more} gap={gap()} />}</Show>
            <Diff<CodeNote>
              file={more.file() ?? file()}
              layout="unified"
              excerpt={shownLines()}
              marks={marks()}
              target={regions.target()}
              css={regions.css()}
              separators={regions.separators()}
              folds={regions.folds()}
              onFoldClick={regions.onFoldClick}
              highlights={regions.highlights()}
              onTokenClick={regions.onTokenClick}
              annotations={between()}
              annotationKey={(annotation) => {
                const note = annotation.metadata;
                return typeof note === "string" ? `explain:${note}` : typeof note === "number" ? `more:${note}` : `pending:${note.pending}:${annotation.side}:${annotation.lineNumber}`;
              }}
              renderAnnotation={(annotation) => {
                const note = untrack(annotation).metadata;
                if (typeof note === "string") return <Show when={regions.explainUnit(note)}>{(unit) => <ExplainRow store={props.store} unit={unit()} />}</Show>;
                if (typeof note === "object") return <PendingDraft store={props.store} n={note.pending} />;
                return <Show when={more.gapAt(note)}>{(gap) => <MoreLinesBar more={more} gap={gap()} />}</Show>;
              }}
            />
            <Show when={more.bottom()}>{(gap) => <MoreLinesBar more={more} gap={gap()} />}</Show>
          </>
        )}
      </Show>
    </div>
  );
}

/**
 * "Comment here" on a place with no draft comment, an untouched candidate the review left out counting
 * as none: an editor for a draft comment on the place's last
 * line, which ⌘↵ saves through `whooper draft add` and Esc or Cancel drops. What the user typed
 * stays through re-reads until then. A submitted or replaced review has no button.
 */
function CommentHere(props: { store: PageStore; place: Place; side: Finding["side"]; hasDrafts: boolean; onSaved(): void }) {
  const [open, setOpen] = createSignal(false);
  const [text, setText] = createSignal("");
  const feedback = createFeedback();
  let button: HTMLButtonElement | undefined;
  const at = () => `${props.place.path.split("/").at(-1)}:${props.place.end_line}`;
  const cancel = () => {
    setOpen(false);
    setText("");
    feedback.clear();
    requestAnimationFrame(() => button?.focus());
  };
  async function save() {
    const words = untrack(text).trim();
    const place = untrack(() => props.place);
    const side = untrack(() => props.side);
    if (!words || feedback.busy()) return;
    let saved = false;
    await feedback.run("Saving the draft comment…", async () => {
      await props.store.changeDraft({ op: "add", path: place.path, side, line: place.end_line, text: words });
      saved = true;
      return { text: `Added a draft comment on ${at()}. It goes out only when you submit the review.` };
    });
    if (!saved) return;
    setText("");
    setOpen(false);
    props.onSaved();
  }
  return (
    <Show
      when={open()}
      fallback={
        <Show when={!props.hasDrafts}>
          <p class="places-none">
            <span class="walk-muted">No draft comment here.</span>
            <Show when={!props.store.locked()}>
              <Button ref={(element: HTMLButtonElement) => { button = element; }} onClick={() => setOpen(true)}>Comment here</Button>
            </Show>
          </p>
        </Show>
      }
    >
      <div class="places-editor" role="group" aria-label={`Draft comment on ${at()}`}>
        <p class="walk-eyebrow">Draft comment on {at()}</p>
        <textarea
          class="w-textarea"
          aria-label="Comment"
          rows={3}
          value={text()}
          ref={(element: HTMLTextAreaElement) => requestAnimationFrame(() => element.focus())}
          onInput={(event) => setText(event.currentTarget.value)}
          onKeyDown={(event) => {
            if (event.key === "Escape") {
              event.preventDefault();
              event.stopPropagation();
              cancel();
            } else if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) {
              event.preventDefault();
              void save();
            }
          }}
        />
        <div class="w-thread-actions">
          <Button variant="primary" disabled={feedback.pending() || !text().trim()} onClick={() => void save()}>
            Save draft <kbd>⌘↵</kbd>
          </Button>
          <Button onClick={cancel}>Cancel</Button>
        </div>
        <FeedbackLine feedback={feedback} held={false} />
      </div>
    </Show>
  );
}

/**
 * A place's suggested comment, under its code in Places to look: what the review's agent would send
 * the author about these lines. Add as draft adds it on its line with `whooper draft add
 * --from-place`, where it shows as a draft comment card with Leave out, Edit, and Discard and posts
 * marked "AI comment (vetted)"; Dismiss hides it for this review with `whooper draft dismiss`. The
 * walkthrough shows it only while the place has no draft comment, the user hasn't dismissed it, and
 * the review takes changes. Once either button saves, the Submit and decision bars say what it did.
 */
function SuggestedComment(props: { store: PageStore; place: Place; side: Finding["side"]; onAdded(id: string): void }) {
  const feedback = createFeedback();
  const suggestion = () => props.place.suggested_comment!;
  const line = () => suggestion().line ?? props.place.end_line;
  const at = () => `${props.place.path.split("/").at(-1)}:${line()}`;
  async function change(add: boolean) {
    if (feedback.busy()) return;
    const place = untrack(() => props.place);
    const where = untrack(at);
    const runId = props.store.state.review!.run_id;
    let said: string | null = null;
    let id: string | undefined;
    await feedback.run(add ? "Adding the draft comment…" : "Dismissing the suggestion…", async () => {
      if (add) {
        const drafts = await props.store.changeDraft({
          op: "add",
          path: place.path,
          side: untrack(() => props.side),
          line: untrack(line),
          text: place.suggested_comment!.body,
          fromPlace: place.id,
        });
        id = drafts.comments?.at(-1)?.id;
        said = `Added the suggested comment on ${where} as a draft. It goes out only when you submit the review.`;
      } else {
        await props.store.changeDraft({ op: "dismiss", place: place.id });
        said = `Dismissed the suggested comment on ${where}.`;
      }
      return {};
    });
    if (!said) return;
    props.store.sayDrafts(runId, said);
    if (id) props.onAdded(id);
  }
  return (
    <section class="w-thread place-suggestion" aria-label={`Suggested comment on ${at()}`}>
      <div class="w-thread-head">
        <p class="w-thread-meta">Suggested comment · {at()}</p>
        <div class="w-thread-buttons">
          <Button variant="primary" disabled={feedback.pending()} onClick={() => void change(true)}>Add as draft</Button>
          <Button disabled={feedback.pending()} onClick={() => void change(false)}>Dismiss</Button>
        </div>
      </div>
      <div class="w-thread-body">
        <Markdown content={suggestion().body} />
      </div>
      <FeedbackLine feedback={feedback} held={false} />
    </section>
  );
}

/** What a place says (PlaceText) and its evidence, under its lines in the code, and its changed lines no test ran or changes no test noticed. */
function PlaceCard(props: { entry: PlaceEntry; gaps: PlaceGapLines | null; onClose?: () => void }) {
  return (
    <div class="place-card">
      <p class="place-card-head">
        <span class="place-number">{props.entry.number}</span>
        <span class="place-title">{props.entry.place.title}</span>
        <Show when={props.onClose}>{(close) => <IconButton label="Close" onClick={() => close()()}><CloseIcon /></IconButton>}</Show>
      </p>
      <PlaceText place={props.entry.place} />
      <p class="place-evidence">{EVIDENCE[props.entry.place.evidence.kind]} · <Inline text={props.entry.place.evidence.detail} /></p>
      <Show when={props.gaps}>{(gaps) => <PlaceGaps gaps={gaps()} />}</Show>
    </div>
  );
}

/** The whole call a click in the calls before and after opened this line for, under the line. */
function CallCard(props: { text: string; onClose(): void }) {
  return (
    <div class="place-card call-card">
      <p class="place-card-head">
        <span class="place-title">Call: <code>{props.text}</code></span>
        <IconButton label="Close" onClick={() => props.onClose()}><CloseIcon /></IconButton>
      </p>
    </div>
  );
}

/** What sits under a line of the walkthrough's code: an open place's reason, or a draft comment with its actions, as the Diff draws it. */
function NoteCard(props: { store: PageStore; note: Note; gapsOf(id: string): PlaceGapLines | null; onClose(): void; onCloseCall(): void }) {
  const call = () => (props.note.kind === "call" ? props.note.text : null);
  return (
    <Show when={!call()} fallback={<CallCard text={call()!} onClose={props.onCloseCall} />}>
    <Show
      when={props.note.kind === "place" ? props.note : null}
      fallback={<DraftThread store={props.store} findingId={(props.note as Extract<Note, { kind: "draft" }>).id} />}
    >
      {(note) => {
        const entry = () => (note() as Extract<Note, { kind: "place" }>).entry;
        return <PlaceCard entry={entry()} gaps={props.gapsOf(entry().place.id)} onClose={props.onClose} />;
      }}
    </Show>
    </Show>
  );
}

/**
 * A review's walkthrough, with the glossary of its About this PR, whose terms its paragraphs mark
 * where each is first used, with the definition a click shows (Inline).
 */
export function Walkthrough(props: Props) {
  const glossary = () => props.store.state.review?.overview?.explainer?.glossary ?? [];
  return (
    <GlossaryProvider value={glossary}>
      <WalkthroughView {...props} />
    </GlossaryProvider>
  );
}

/**
 * A review's walkthrough, Whooper's overview of the change read top to bottom: About this PR, in
 * plain words: its point, why, what it does, how, its design decisions, where it fits, and its terms;
 * the PR's description as its author wrote it; the places to
 * look, a list beside the selected place, the first until j, k, or a click selects another, with
 * its reason, evidence, its lines, and its draft comments or Comment here, then the draft comments at no place; the calls before and after; what Whooper
 * checked and didn't; then the change layer by layer, each with its line excerpts and a read check
 * that folds it. A navigator on the left lists the parts, layers, and places, and folds to a rail,
 * on its own while the walkthrough is too narrow for it beside the column, as with the Ask panel open.
 * Each view's summary sits where its question comes up, when the view is on and has data: the
 * inputs whose result changed under About this PR's What it does; each place's changed lines no test ran and
 * changes no test noticed under it, and the rest after the places; how the changed code connects
 * where the layers start. Each of those three has a button that shows its view in full in the
 * walkthrough's place. Each section folds behind its title and stays open or folded for every
 * review while the page stays loaded; j and k open Places to look, and opening a layer opens the
 * layers. The decision waits in the corner until you click it or reach the end, and Hide folds it
 * back there.
 */
function WalkthroughView(props: Props) {
  const review = () => props.store.state.review as Review & { overview: Overview };
  const runId = untrack(() => review().run_id);
  const memory = props.memory;
  const { readLayers, decided, decideHidden, setDecideHidden, navCollapsed, setNavCollapsed, sectionOpen, setSectionOpen } = memory;
  // Too narrow for the navigator beside a readable column, as when the Ask panel opens in a small
  // window, the navigator folds to its rail; the fold the user chose stays as it was.
  const fit = createNarrowFold(NARROW_WALKTHROUGH_REM);
  const railed = () => navCollapsed() || fit.folded();
  const unfoldNav = () => {
    setNavCollapsed(false);
    fit.open();
  };
  const foldNav = () => {
    setNavCollapsed(true);
    fit.close();
  };
  // Plain copies, not the store's proxies: the diff's annotations carry places and findings as their
  // metadata, which Pierre reads outside any tracking scope. Each keeps what a live re-read didn't
  // change, down to the layers' files, so their diffs aren't drawn again, which would scroll a long
  // line back to its start.
  const overview = createSameMemo(() => snapshot(review().overview));
  const findings = createSameMemo(() => snapshot(draftFindings(review())));
  const patchFiles = createSameMemo(() => (review().patch ? parsePatchFiles(review().patch).flatMap((parsed) => parsed.files) : []));
  const placesPatchFiles = createSameMemo(() => {
    const text = review().places_patch;
    return text ? parsePatchFiles(text).flatMap((parsed) => parsed.files) : [];
  });
  const places = createSameMemo((): PlaceEntry[] => overview().places.map((place, index) => ({ place, number: index + 1 })));

  /** The layers with their files, and a last "Other places to look" for places outside every layer's lines. */
  const layers = createSameMemo((): LayerEntry[] => {
    const covered = (entry: PlaceEntry) => overview().layers.some((layer) => layer.ranges.some((range) => overlaps(range, entry.place)));
    const others = places().filter((entry) => !covered(entry));
    const all: Layer[] = [
      ...overview().layers,
      ...(others.length > 0 ? [{ id: "other-places", title: "Other places to look", intent: "The places to look outside the layers above.", read_hint: "read" as const, ranges: others.map((entry) => entry.place) }] : []),
    ];
    return all.map((layer, index) => ({
      layer,
      number: index + 1,
      files: [...new Set(layer.ranges.map((range) => range.path))].map((path) => {
        const ranges = layer.ranges.filter((range) => range.path === path);
        return {
          path,
          file: fileAt(patchFiles(), path),
          ranges: ranges.map((range) => ({ start: range.start_line, end: range.end_line })),
          places: places().filter((entry) => ranges.some((range) => overlaps(range, entry.place))),
        };
      }),
    }));
  });
  /** Where each place's lines show: the first layer file that holds them. */
  const homeOf = (id: string) => layers().flatMap((entry) => entry.files.map((file) => ({ entry, file }))).find(({ file }) => file.places.some((item) => item.place.id === id));
  /** The layer file that shows a draft comment or call on line `line` of `path`: the first whose
   * ranges hold it, so one in a file that two layers show, such as at line 7 when layer 1 shows
   * lines 1–8 and layer 3 lines 6–8, shows once, in layer 1. */
  const holderAt = (path: string, line: number) =>
    layers().flatMap((entry) => entry.files).find((file) => file.path === path && file.ranges.some((range) => line >= range.start && line <= range.end));

  const [read, setReadValue] = createSignal<ReadonlySet<string>>(readLayers.get(runId) ?? new Set());
  const resume = untrack(() => props.resume ?? null);
  const [reopened, setReopened] = createSignal<ReadonlySet<string>>(new Set(resume?.reopened));
  /** The place selected in Places to look, the first until j, k, or a click selects another. */
  const [current, setCurrent] = createSignal(resume?.current ?? 0);
  const [openPlace, setOpenPlace] = createSignal<string | null>(null);
  /** The layer file whose mark opened the open place's reason, where it shows; null for the place's home, as look opens it. */
  const [openedIn, setOpenedIn] = createSignal<LayerFile | null>(null);
  /** The layer file the reason of open place `id` shows in: one place's lines may show in two layers, and its reason shows once. */
  const reasonIn = (id: string) => openedIn() ?? homeOf(id)?.file;
  const [target, setTarget] = createSignal<{ path: string; range: DiffTarget } | null>(null);
  const [decideOpen, setDecideOpen] = createSignal(decided.has(runId));
  let scroller: HTMLDivElement | undefined;
  // Where the walkthrough was scrolled when a view opened in full in its place, and the button that opened it.
  let scrolledTo = 0;
  let opener: HTMLButtonElement | undefined;
  /** Shows view `id` in full in the walkthrough's place; coming back finds the walkthrough where it was, with the focus on `button`. */
  function openView(id: FullViewId, button: HTMLButtonElement) {
    scrolledTo = scroller?.scrollTop ?? 0;
    opener = button;
    props.onOpenView(id);
  }

  const isRead = (id: string) => read().has(id);
  const folded = (layer: Layer) => (isRead(layer.id) || layer.read_hint === "skip") && !reopened().has(layer.id);
  /** Opens layer `id`, and the layers' section with it, or folds the layer again. */
  const reopen = (id: string, open: boolean) => {
    if (open) setSectionOpen("layers", true);
    setReopened((now) => (open ? new Set([...now, id]) : new Set([...now].filter((item) => item !== id))));
  };
  function toggleRead(id: string) {
    setReadValue((now) => {
      const next = new Set(now);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      readLayers.set(runId, next);
      return next;
    });
    // A layer you finish folds; its one line stays where you are reading.
    reopen(id, false);
    requestAnimationFrame(() => scroller?.querySelector<HTMLElement>(`[data-layer="${id}"]`)?.scrollIntoView?.({ block: "nearest" }));
  }
  const openDecide = () => {
    decided.add(runId);
    setDecideOpen(true);
    setDecideHidden(false);
  };

  /** Opens place `index`: its layer unfolds, its lines scroll into view, and its reason opens under them. */
  function look(index: number) {
    const entry = untrack(places)[index];
    if (!entry) return;
    const home = untrack(() => homeOf(entry.place.id));
    if (home) reopen(home.entry.layer.id, true);
    setCurrent(index);
    setOpenedIn(null);
    setOpenPlace(entry.place.id);
    setTarget({ path: entry.place.path, range: { start: entry.place.start_line, end: entry.place.end_line } });
  }
  /** Selects place `index` in Places to look and scrolls it into view; the focus on a place in its
   * list moves to the newly selected one. */
  function select(index: number) {
    if (!untrack(places)[index]) return;
    setSectionOpen("places", true);
    const focused = document.activeElement?.closest?.(`[data-places="${runId}"] [role="tab"]`);
    setCurrent(index);
    if (focused) document.getElementById(`place-tab-${runId}-${index + 1}`)?.focus();
    requestAnimationFrame(() => document.getElementById(`place-panel-${runId}`)?.scrollIntoView?.({ block: "nearest" }));
  }
  /** Shows what a count of the new-commits line asked for: a place selected in Places to look; a
   * layer unfolded and scrolled to; a draft comment's place selected, or the layer that holds it
   * unfolded, and its card scrolled to and focused. */
  function showJump(target: SinceTarget) {
    if (target.kind === "place") {
      select(untrack(places).findIndex((entry) => entry.place.id === target.id));
      return;
    }
    if (target.kind === "layer") {
      reopen(target.id, true);
      requestAnimationFrame(() => scroller?.querySelector<HTMLElement>(`[data-layer="${target.id}"]`)?.scrollIntoView?.({ block: "start" }));
      return;
    }
    const at = untrack(places).findIndex((entry) => untrack(() => draftsAt(entry.place.id)).includes(target.id));
    if (at >= 0) select(at);
    else {
      const finding = untrack(findings).find((f) => f.id === target.id);
      const holder = finding && untrack(() => holderAt(finding.path, finding.line));
      const home = holder && untrack(layers).find((entry) => entry.files.includes(holder));
      if (home) reopen(home.layer.id, true);
    }
    requestAnimationFrame(() => {
      const card = scroller?.querySelector<HTMLElement>(`[data-draft-id="${CSS.escape(target.id)}"]`);
      card?.scrollIntoView?.({ block: "center" });
      card?.focus({ preventScroll: true });
    });
  }
  createEffect(
    () => props.jump ?? null,
    (target) => {
      if (!target) return;
      untrack(() => {
        showJump(target);
        props.onJumped?.();
      });
    },
  );
  /** j and k: the next or previous place in Places to look, wrapping at the ends. */
  const step = (by: number) => {
    const count = untrack(places).length;
    if (count === 0) return;
    select((Math.min(Math.max(untrack(current), 0), count - 1) + by + count) % count);
  };
  /** A click on a mark in the gutter of layer file `file` opens its reason there, or closes it. */
  const toggleMark = (id: string, file: LayerFile) => {
    const index = untrack(places).findIndex((entry) => entry.place.id === id);
    if (untrack(openPlace) === id && untrack(() => reasonIn(id)) === file) setOpenPlace(null);
    else {
      setCurrent(index);
      setOpenedIn(file);
      setOpenPlace(id);
    }
  };
  /** The call whose line a click in the flow diagram opened, written whole under that line. */
  const [openCall, setOpenCall] = createSignal<{ path: string; line: number; text: string } | null>(null);
  /** A call in the flow diagram opens its line where a layer shows it, with the whole call under it. */
  function openLine(path: string, line: number, text: string) {
    setOpenCall({ path, line, text });
    // The layer whose file shows the call's note, or else the first that shows its line among the 3 around its lines.
    const holder = untrack(() => holderAt(path, line));
    const home = untrack(layers).find((entry) => holder ? entry.files.includes(holder) : entry.files.some((file) => file.path === path && file.ranges.some((range) => line >= range.start - 3 && line <= range.end + 3)));
    if (home) reopen(home.layer.id, true);
    setTarget({ path, range: { start: line, end: line } });
  }

  // Back from a view in full: the walkthrough scrolled where it was, which hiding it may forget, and
  // the focus on the button that opened the view.
  const shows = createMemo(() => props.active);
  createEffect(shows, (now, before) => {
    if (!now || before !== false) return;
    if (scroller) scroller.scrollTop = scrolledTo;
    opener?.focus();
  });

  /** Where the walkthrough is now, for coming back to it from the Diff; hidden behind a view in full,
   * where it was when that view opened. */
  const spotNow = (): WalkSpot => {
    const base = { reopened: [...untrack(reopened)], current: untrack(current) };
    const scrollTop = untrack(() => props.active) ? (scroller?.scrollTop ?? 0) : scrolledTo;
    if (!scroller || !untrack(() => props.active)) return { ...base, anchor: -1, offset: 0, scrollTop };
    const top = scroller.getBoundingClientRect().top;
    const anchors = [...scroller.querySelectorAll<HTMLElement>(SPOT_ANCHORS)];
    // The last section, layer, or excerpt that starts at or above the top: the innermost one there.
    const anchor = anchors.reduce((last, element, index) => (element.getBoundingClientRect().top <= top + 1 ? index : last), -1);
    return { ...base, anchor, offset: anchor >= 0 ? top - anchors[anchor].getBoundingClientRect().top : 0, scrollTop };
  };
  props.keepSpot?.(spotNow);
  /** Scrolls back to `spot`: its section at the top, as far into it as it was, kept there while the
   * diffs above it draw, for RESUME_FRAMES frames or until the user scrolls. */
  function scrollToSpot(spot: WalkSpot) {
    let frames = RESUME_FRAMES;
    const stop = () => (frames = 0);
    const place = () => {
      if (!scroller || frames-- <= 0) return;
      const anchor = spot.anchor >= 0 ? scroller.querySelectorAll<HTMLElement>(SPOT_ANCHORS)[spot.anchor] : undefined;
      if (anchor) scroller.scrollTop += anchor.getBoundingClientRect().top - scroller.getBoundingClientRect().top + spot.offset;
      else scroller.scrollTop = spot.scrollTop;
      requestAnimationFrame(place);
    };
    for (const event of ["wheel", "pointerdown", "keydown", "touchstart"]) scroller?.addEventListener(event, stop, { once: true });
    if (scroller) scroller.scrollTop = spot.scrollTop;
    requestAnimationFrame(place);
  }
  onSettled(() => {
    if (resume) scrollToSpot(resume);
  });
  // PROTOTYPE (answerDrafts.tsx): a draft's place link in the Ask panel shows it here: the layer
  // whose excerpt holds its line opens, and the line scrolls into view, highlighted; or the decision
  // bar opens with the focus in the review message's box. A line no layer shows is the Diff's to show.
  // Behind a view in full the walkthrough is hidden, and the link shows nothing until the user goes
  // back; a link from there would want to close the view first.
  useDraftView(props.store, {
    reveal(place) {
      if (place.kind === "message") {
        if (props.canDecide) {
          openDecide();
          requestAnimationFrame(() => scroller?.closest(".walkthrough")?.querySelector<HTMLElement>(".decide-bar textarea")?.focus());
        }
        return true;
      }
      const holder = untrack(() => holderAt(place.path, place.line));
      const home = holder && untrack(layers).find((entry) => entry.files.includes(holder));
      if (!home) return false;
      reopen(home.layer.id, true);
      setTarget({ path: place.path, range: { start: place.line, end: place.line, old: place.side === "LEFT" } });
      return true;
    },
    showInDiff(place) {
      if (place.kind === "line") props.onDraftInDiff?.({ path: place.path, start: place.line, end: place.line, old: place.side === "LEFT" });
    },
  });

  onSettled(() => {
    const keys = (event: KeyboardEvent) => {
      if (!untrack(() => props.active) || event.defaultPrevented) return;
      if (event.key === "Escape" && untrack(openPlace)) {
        setOpenPlace(null);
        return;
      }
      if (typing(event) || event.metaKey || event.ctrlKey || event.altKey || (event.key !== "j" && event.key !== "k")) return;
      if (overlayOpen()) return;
      event.preventDefault();
      step(event.key === "j" ? 1 : -1);
    };
    document.addEventListener("keydown", keys);
    return () => document.removeEventListener("keydown", keys);
  });

  const scrollTo = (selector: string) => scroller?.querySelector<HTMLElement>(selector)?.scrollIntoView?.({ block: "start" });
  const showCalls = () => props.views.isOn("calls") && viewHasData("calls", review());
  const showCoChange = () => props.views.isOn("co-change") && viewHasData("co-change", review());
  const connections = () => (props.views.isOn("connections") ? review().connections : null);
  const examples = () => (props.views.isOn("inputs") ? review().examples : null);
  const testGaps = () => (props.views.isOn("test-gaps") ? review().test_gaps : null);
  /** Each place's changed lines no test ran and changes no test noticed, once Whooper measured them. */
  const placeGaps = createMemo(() => {
    const gaps = testGaps();
    return new Map(gaps ? places().flatMap((entry): Array<[string, PlaceGapLines]> => {
      const found = gapsAt(gaps, entry.place);
      return found ? [[entry.place.id, found]] : [];
    }) : []);
  });
  const gapsOf = (id: string) => placeGaps().get(id) ?? null;
  /** The file a place's code shows from: places.patch, or diff.patch for a review from before Whooper saved it. */
  const codeFile = (place: Place) => fileAt(placesPatchFiles(), place.path) ?? fileAt(patchFiles(), place.path);
  /** The side of the diff a place's lines are on: the old side only in a deleted file. */
  const sideOf = (place: Place): Finding["side"] => (codeFile(place)?.type === "deleted" ? "LEFT" : "RIGHT");
  const atPlace = (finding: Finding, place: Place) =>
    finding.path === place.path && finding.side === sideOf(place) && finding.line >= place.start_line && finding.line <= place.end_line;
  /** The IDs of each place's draft comments, Whooper's and the user's, on its file and inside its lines;
   * IDs, so a re-read that changes a comment keeps its card and any edit in it. */
  const placeDrafts = createMemo(() => new Map(places().map((entry): [string, string[]] => [entry.place.id, findings().filter((finding) => atPlace(finding, entry.place)).map((finding) => finding.id)])));
  const draftsAt = (id: string) => placeDrafts().get(id) ?? [];
  /** The candidates the review left out that the user hasn't included or left out since. Each shows at
   * its place, but counts as no draft comment there until the user includes or leaves it out. */
  const untouched = createMemo(() => new Set(leftOutByWhooper(review())));
  /** How many draft comments sit on a place's lines, leaving out the untouched candidates. */
  const draftCount = (id: string) => draftsAt(id).filter((finding) => !untouched().has(finding)).length;
  /** Whether Places to look offers place's suggested comment: it has one, no draft comment sits on its
   * lines, the user didn't dismiss it, and the review takes changes. */
  const suggests = (place: Place) =>
    place.suggested_comment !== undefined && draftCount(place.id) === 0 && !review().drafts.dismissed?.includes(place.id) && !props.store.locked();
  /** The draft comments at no place to look, which show after Places to look. */
  const otherDrafts = createSameMemo(() => findings().filter((finding) => !places().some((entry) => atPlace(finding, entry.place))).map((finding) => finding.id));
  const selectedIndex = () => Math.min(Math.max(current(), 0), places().length - 1);
  const selected = () => places()[selectedIndex()] ?? null;
  const nextPlace = () => places()[(selectedIndex() + 1) % places().length];
  // For the find bar: each place to look not selected, sorted before or after the selected one, and
  // each folded layer's words, code, and draft comments; a match in one selects the place or unfolds
  // the layer. A folded section's body stays drawn, hidden, and the find bar reads it itself.
  provideHidden(() => {
    if (!props.active) return [];
    const drafts = (ids: readonly string[]) => ids.flatMap((id) => findings().filter((finding) => finding.id === id).map((finding) => draftText(review(), finding)));
    const panel = document.getElementById(`place-panel-${runId}`);
    const at = selectedIndex();
    const hiddenPlaces = places().flatMap((entry) => {
      const index = entry.number - 1;
      if (index === at) return [];
      const place = entry.place;
      return [{
        at: panel,
        edge: index < at ? ("start" as const) : ("end" as const),
        texts: [
          place.title,
          ...placeTexts(place),
          `${EVIDENCE[place.evidence.kind]} · ${plain(place.evidence.detail)}`,
          ...excerptLines(codeFile(place), [{ start: place.start_line, end: place.end_line }]),
          ...drafts(draftsAt(place.id)),
          ...(suggests(place) ? [plain(place.suggested_comment!.body)] : []),
        ],
        reveal: () => select(index),
      }];
    });
    const hiddenLayers = layers().flatMap((entry) => {
      if (!folded(entry.layer)) return [];
      const ids = findings().filter((finding) => entry.files.some((file) => file === holderAt(finding.path, finding.line))).map((finding) => finding.id);
      return [{
        at: scroller?.querySelector(`[data-layer="${entry.layer.id}"]`),
        edge: "end" as const,
        texts: [plain(entry.layer.intent), ...entry.files.flatMap((file) => excerptLines(file.file, file.ranges)), ...drafts(ids)],
        reveal: () => reopen(entry.layer.id, true),
      }];
    });
    return [...hiddenPlaces, ...hiddenLayers];
  });
  /** Narrower than the list beside a place's code, the list stacks above the selected place. */
  const stack = createNarrowFold(NARROW_PLACES_REM);
  /** About this PR, from the explainer and whatever an older review wrote instead. */
  const about = createMemo(() => aboutOf(overview()));
  /** Where a link to code in About this PR goes on GitHub: the line at the reviewed head. */
  const codeHref = (path: string, line: number) => {
    const head = props.store.state.shown?.run?.head_sha;
    return head ? `https://github.com/${review().repo}/blob/${head}/${path.split("/").map(encodeURIComponent).join("/")}#L${line}` : null;
  };
  /** A link to code in About this PR: its line, unfolded and scrolled to, where a layer shows it
   * among the 3 lines around its excerpts, or else the line on GitHub. */
  const showCode = (path: string, line: number) => {
    const home = untrack(layers).find((entry) => entry.files.some((file) => file.path === path && file.ranges.some((range) => line >= range.start - 3 && line <= range.end + 3)));
    if (home) {
      reopen(home.layer.id, true);
      setTarget({ path, range: { start: line, end: line } });
      return;
    }
    const url = codeHref(path, line);
    if (url) void props.store.openUrl(url).catch(() => undefined);
  };
  /** The undo and can-break lines, under the description, when the overview has either. */
  const showRisk = () => Boolean(overview().undo || overview().can_break);
  /** The boxes of the stack map, under them, for a PR in a stack Whooper read. */
  const stackMap = createSameMemo(() => {
    const stack = props.store.state.shown?.stack;
    return stack ? stackEntries(stack, overview().stack_labels, review().pr) : [];
  });
  /** For a follow-up review, the comments the user posted and what became of each. */
  const comments = createSameMemo(() => yourComments(props.store.state.shown?.follow_up, overview()));
  // The same entries while they read the same, so a new read of the review keeps the navigator's buttons, and the focus on one.
  const parts = createSameMemo(() => [
    { id: "verdict", name: "Verdict" },
    { id: "explainer", name: EXPLAINER_TITLE },
    ...(props.store.state.shown?.follow_up ? [{ id: "your-comments", name: "Your comments" }] : []),
    { id: "description", name: "Description" },
    ...(showRisk() ? [{ id: "risk", name: RISK_TITLE }] : []),
    ...(stackMap().length > 0 ? [{ id: "stack", name: "Stack" }] : []),
    { id: "places", name: "Places to look", count: places().length },
    ...(showCalls() ? [{ id: "calls", name: viewName("calls") }] : []),
    { id: "checked", name: `What ${TITLE} checked` },
    ...(connections() ? [{ id: "connections", name: viewName("connections") }] : []),
  ]);
  /** The PR's description as its author wrote it, which the walkthrough opens with. */
  const description = () => props.store.state.shown?.description?.trim() || null;
  const descriptionCount = () => {
    const text = description();
    return text ? plural(text.split(/\s+/).length, "word") : "none";
  };
  const fileCount = () => new Set(layers().flatMap((entry) => entry.files.map((file) => file.path))).size;
  /** One file of a layer: its excerpts, with the places' marks, the open place's reason, and Whooper's draft comments. */
  function LayerFileView(fileProps: { file: LayerFile }) {
    const side = () => (fileProps.file.file?.type === "deleted" ? "deletions" : "additions");
    const marks = createSameMemo((): DiffMark[] => fileProps.file.places.map((entry) => ({ id: entry.place.id, label: String(entry.number), start: entry.place.start_line, end: entry.place.end_line })));
    const placeNotes = createMemo(() => new Map(fileProps.file.places.map((entry): [string, DiffLineAnnotation<Note>] => [entry.place.id, { side: side(), lineNumber: entry.place.end_line, metadata: { kind: "place", entry } }])));
    const draftNotes = createSameMemo(() => findings()
      // Only in the first layer whose lines hold it, not in another's context lines or a later layer that shows the same lines, so each shows once.
      .filter((finding) => holderAt(finding.path, finding.line) === fileProps.file)
      .map((finding): DiffLineAnnotation<Note> => ({ side: finding.side === "LEFT" ? "deletions" : "additions", lineNumber: finding.line, metadata: { kind: "draft", id: finding.id } })));
    // The pending drafts from an Ask answer on this file's lines, in the same layer file as a draft comment there would be.
    const pendingNotes = createSameMemo(() => pendingOn(props.store, fileProps.file.path)
      .filter((d) => holderAt(fileProps.file.path, d.line) === fileProps.file)
      .map((d): DiffLineAnnotation<Note> => ({ side: d.side === "LEFT" ? "deletions" : "additions", lineNumber: d.line, metadata: { kind: "pending", n: d.n } })));
    const callNote = createMemo((): DiffLineAnnotation<Note> | null => {
      const call = openCall();
      if (!call || holderAt(call.path, call.line) !== fileProps.file) return null;
      return { side: side(), lineNumber: call.line, metadata: { kind: "call", text: call.text } };
    });
    const annotations = () => {
      const open = openPlace();
      const note = open && reasonIn(open) === fileProps.file ? placeNotes().get(open) : undefined;
      const call = callNote();
      return [...explainNotes(), ...draftNotes(), ...pendingNotes(), ...(note ? [note] : []), ...(call ? [call] : []), ...moreNotes()];
    };
    let box: HTMLDivElement | undefined;
    const more = createMoreLines({
      store: props.store,
      path: () => fileProps.file.path,
      file: () => fileProps.file.file,
      start: (file) => excerptWindows(file, fileProps.file.ranges),
      context: 3,
      root: () => box,
    });
    // A bar of hidden lines between two excerpts sits under the last line above it.
    const moreNotes = createSameMemo(() => more.between().map((gap): DiffLineAnnotation<Note> => ({ side: "additions", lineNumber: gap.from - 1, metadata: { kind: "more", from: gap.from } })));
    const targeted = createMemo(() => {
      const now = target();
      return now && now.path === fileProps.file.path && fileProps.file.ranges.some((range) => now.range.start <= range.end + 3 && now.range.end >= range.start - 3) ? now : null;
    });
    const shownRanges = () => (more.file() ? more.windows() : fileProps.file.ranges);
    const regions = createCodeRegions({
      path: () => fileProps.file.path,
      // The lines the Diff draws, which its excerpt cuts from the file.
      file: () => {
        const file = more.file() ?? fileProps.file.file;
        return file && excerptFile(file, shownRanges());
      },
      // Lines with a mark, a draft comment, a pending draft, or an open call.
      keep: () => [
        ...fileProps.file.places.flatMap((entry) => Array.from({ length: entry.place.end_line - entry.place.start_line + 1 }, (_, i) => entry.place.start_line + i)),
        ...[...draftNotes(), ...pendingNotes()].filter((note) => note.side === "additions").map((note) => note.lineNumber),
        ...(callNote() ? [callNote()!.lineNumber] : []),
      ],
      target: () => targeted()?.range ?? null,
      root: () => box,
    });
    // Explain this code's rows, each under its function's declaration.
    const explainNotes = createSameMemo(() => regions.explainLines().map(({ line, key }): DiffLineAnnotation<Note> => ({ side: "additions", lineNumber: line, metadata: { kind: "explain", key } })));
    return (
      <div class="walk-file" data-path={fileProps.file.path} data-target={targeted() ? "" : undefined} tabindex="-1" ref={(element: HTMLDivElement) => { box = element; }}>
        <Show when={fileProps.file.file} fallback={<p class="walk-note">{fileProps.file.path} isn't in the review's diff.</p>}>
          {(file) => (
            <>
              <regions.Bar />
              <Show when={more.top()}>{(gap) => <MoreLinesBar more={more} gap={gap()} />}</Show>
              <Diff<Note>
                file={more.file() ?? file()}
                layout="unified"
                excerpt={shownRanges()}
                marks={marks()}
                onMark={(id) => toggleMark(id, fileProps.file)}
                target={regions.target()}
                css={regions.css()}
                separators={regions.separators()}
                folds={regions.folds()}
                onFoldClick={regions.onFoldClick}
                highlights={regions.highlights()}
                onTokenClick={regions.onTokenClick}
                annotations={annotations()}
                annotationKey={(annotation) => noteKey(annotation)}
                renderAnnotation={(annotation) => {
                  const note = untrack(annotation).metadata;
                  if (note.kind === "more") return <Show when={more.gapAt(note.from)}>{(gap) => <MoreLinesBar more={more} gap={gap()} />}</Show>;
                  if (note.kind === "explain") return <Show when={regions.explainUnit(note.key)}>{(unit) => <ExplainRow store={props.store} unit={unit()} />}</Show>;
                  if (note.kind === "pending") return <PendingDraft store={props.store} n={note.n} />;
                  return <NoteCard store={props.store} note={annotation().metadata} gapsOf={gapsOf} onClose={() => setOpenPlace(null)} onCloseCall={() => setOpenCall(null)} />;
                }}
              />
              <Show when={more.bottom()}>{(gap) => <MoreLinesBar more={more} gap={gap()} />}</Show>
            </>
          )}
        </Show>
      </div>
    );
  }

  return (
    <div class="walkthrough" ref={fit.observe} hidden={!props.active} data-rail={railed() ? "" : undefined}>
      <nav class="walk-nav" aria-label="Walkthrough">
        <Show
          when={!railed()}
          fallback={
            <button type="button" class="walk-rail" aria-expanded="false" title="Open the walkthrough's navigator" onClick={unfoldNav}>
              <ChevronsRightIcon />
              <span class="walk-rail-label">Walkthrough</span>
              <span class="walk-ticks" aria-hidden="true">
                <For each={layers()}>{(entry) => <span class="walk-tick" data-read={isRead(entry.layer.id) ? "" : undefined} />}</For>
                <span class="walk-ticks-gap" />
                <For each={places()}>{(entry) => <span class="walk-tick" data-kind="place" data-current={current() === entry.number - 1 ? "" : undefined} />}</For>
              </span>
            </button>
          }
        >
          <p class="walk-nav-heading">
            Walkthrough
            <IconButton class="walk-nav-collapse" label="Collapse the navigator" onClick={foldNav}><ChevronsLeftIcon /></IconButton>
          </p>
          <ul class="walk-nav-parts">
            <For each={parts()}>
              {(part) => (
                <li>
                  <button type="button" onClick={() => scrollTo(`[data-part="${part.id}"]`)}>
                    <span>{part.name}</span>
                    <Show when={part.count !== undefined}><span class="walk-count">{part.count}</span></Show>
                  </button>
                </li>
              )}
            </For>
          </ul>
          <p class="walk-nav-heading">Layers <span class="walk-count">{layers().filter((entry) => isRead(entry.layer.id)).length} of {layers().length} read</span></p>
          <ul class="walk-nav-layers">
            <For each={layers()}>
              {(entry) => (
                <li>
                  <button type="button" class="walk-check" aria-pressed={isRead(entry.layer.id) ? "true" : "false"} aria-label={`Layer ${entry.number} read`} onClick={() => toggleRead(entry.layer.id)}><CheckIcon /></button>
                  <button
                    type="button"
                    class="walk-nav-layer"
                    onClick={() => {
                      reopen(entry.layer.id, true);
                      requestAnimationFrame(() => scrollTo(`[data-layer="${entry.layer.id}"]`));
                    }}
                  >
                    <span>{entry.number} · {entry.layer.title}</span>
                    <span class="walk-count">{plural(entry.files.length, "file")}{entry.layer.read_hint === "read" ? "" : ` · ${HINT[entry.layer.read_hint]}`}</span>
                  </button>
                </li>
              )}
            </For>
          </ul>
          <p class="walk-nav-heading">
            Places to look <span class="walk-count">{current() < 0 ? places().length : `${current() + 1} of ${places().length}`}</span>
            <span class="walk-keys" title="Next and previous place to look"><kbd>j</kbd><kbd>k</kbd></span>
          </p>
          <ol class="walk-nav-places">
            <For each={places()}>
              {(entry) => (
                <li>
                  <button type="button" aria-current={current() === entry.number - 1 ? "true" : undefined} onClick={() => look(entry.number - 1)}>
                    <span class="place-number">{entry.number}</span>
                    <span class="walk-nav-place-text">{entry.place.title}<span class="walk-count">{rangeText(entry.place)}</span></span>
                  </button>
                </li>
              )}
            </For>
          </ol>
        </Show>
      </nav>
      <div class="walk-main">
        <div
          class="walk-scroll"
          ref={(element: HTMLDivElement) => { scroller = element; }}
          onScroll={(event) => {
            const box = event.currentTarget;
            // A bar the user hid stays folded.
            if (props.canDecide && !untrack(decideOpen) && !untrack(decideHidden) && box.scrollTop + box.clientHeight >= box.scrollHeight - 4) openDecide();
          }}
        >
          <div class="walk-column">
            <div data-part="verdict">
              {props.top}
              <OverviewProblems problems={review().overview_problems} />
              <OverviewProblems problems={review().dropped_problems} />
            </div>
            <FoldSection
              part="explainer"
              runId={runId}
              title={EXPLAINER_TITLE}
              foldedNote={aboutGist(about()) ? plain(aboutGist(about())!) : undefined}
              open={sectionOpen("explainer")}
              onToggle={(open) => setSectionOpen("explainer", open)}
              class="walk-prose"
            >
              <Show when={aboutShows(about()) || examples()} fallback={<p class="walk-muted">{NO_EXPLAINER}</p>}>
                <AboutBody
                  about={about()}
                  codeHref={codeHref}
                  onCode={showCode}
                  extra={<Show when={examples()}>{(found) => <ExamplesLine examples={found()} onOpen={(button) => openView("inputs", button)} />}</Show>}
                />
              </Show>
              {/* A local review is read-only here: its agent starts captures with review-local --capture. */}
              <Show when={props.views.isOn("capture") && ((review().captures.length) > 0 || (!props.store.isLocal() && !props.store.earlier()))}>
                <CaptureLine
                  store={props.store}
                  captures={review().captures}
                  canStart={!props.store.isLocal() && !props.store.earlier()}
                  onOpen={(button) => openView("capture", button)}
                />
              </Show>
              <ExplainRun store={props.store} missing={aboutIsOld(overview())} />
            </FoldSection>
            <Show when={props.store.state.shown?.follow_up}>
              <FoldSection
                part="your-comments"
                runId={runId}
                title="Your comments"
                count={addressedText(comments())}
                open={sectionOpen("your-comments")}
                onToggle={(open) => setSectionOpen("your-comments", open)}
                class="walk-prose"
              >
                <YourComments store={props.store} comments={comments()} summary={overview().follow_up?.summary ?? null} />
              </FoldSection>
            </Show>
            <FoldSection
              part="description"
              runId={runId}
              title="Description"
              count={descriptionCount()}
              open={sectionOpen("description")}
              onToggle={(open) => setSectionOpen("description", open)}
              class="walk-prose"
            >
              <Show when={description()} fallback={<p class="walk-muted">No description.</p>}>
                {(text) => <DescriptionText store={props.store} text={text()} id={`description-text-${runId}`} />}
              </Show>
            </FoldSection>
            <Show when={showRisk()}>
              <FoldSection
                part="risk"
                runId={runId}
                title={RISK_TITLE}
                foldedNote={overview().undo ? `${UNDO_WORDS[overview().undo!.level]} to undo` : plain(overview().can_break ?? "")}
                open={sectionOpen("risk")}
                onToggle={(open) => setSectionOpen("risk", open)}
                class="walk-prose"
              >
                <dl class="walk-risk">
                  <Show when={overview().undo}>
                    {(undo) => (
                      <div>
                        <dt>Undo</dt>
                        <dd><strong>{UNDO_WORDS[undo().level]}</strong> — <Inline text={undo().reason} /></dd>
                      </div>
                    )}
                  </Show>
                  <Show when={overview().can_break}>
                    {(text) => (
                      <div>
                        <dt>Can break</dt>
                        <dd><Inline text={text()} /></dd>
                      </div>
                    )}
                  </Show>
                </dl>
              </FoldSection>
            </Show>
            <Show when={stackMap().length > 0}>
              <FoldSection
                part="stack"
                runId={runId}
                title="Stack"
                count={`PR ${stackMap().findIndex((entry) => entry.kind === "this") + 1} of ${stackMap().length}`}
                open={sectionOpen("stack")}
                onToggle={(open) => setSectionOpen("stack", open)}
              >
                <StackMap store={props.store} entries={stackMap()} repo={review().repo} cut={props.store.state.shown?.stack?.cut === true} />
              </FoldSection>
            </Show>
            <FoldSection
              part="places"
              runId={runId}
              title="Places to look"
              count={String(places().length)}
              openNote={places().length > 1 ? "j and k step through them" : undefined}
              open={sectionOpen("places")}
              onToggle={(open) => setSectionOpen("places", open)}
            >
              <PlacesRewrite store={props.store} />
              <Show when={places().length > 0} fallback={<p class="walk-muted">{TITLE} named no places to look.</p>}>
                <div class="places-step" ref={stack.observe} data-places={runId} data-stacked={stack.narrow() ? "" : undefined}>
                  <div class="places-list" role="tablist" aria-orientation="vertical" aria-label="Places to look">
                    <For each={places()}>
                      {(entry) => (
                        <button
                          type="button"
                          role="tab"
                          id={`place-tab-${runId}-${entry.number}`}
                          aria-selected={selectedIndex() === entry.number - 1 ? "true" : "false"}
                          aria-controls={`place-panel-${runId}`}
                          onClick={() => select(entry.number - 1)}
                        >
                          <span class="place-number">{entry.number}</span>
                          <span class="places-list-text">
                            <span>{entry.place.title}</span>
                            <span class="walk-count">
                              {rangeText(entry.place)}
                              {draftCount(entry.place.id) > 0 ? ` · ${plural(draftCount(entry.place.id), "draft comment")}` : ""}
                            </span>
                            <Show when={changedSince(review(), "places", entry.place.id)}>
                              <ChangedTag />
                            </Show>
                          </span>
                        </button>
                      )}
                    </For>
                  </div>
                  <div class="places-place" role="tabpanel" id={`place-panel-${runId}`} tabindex="-1" aria-labelledby={`place-tab-${runId}-${selectedIndex() + 1}`}>
                    {/* Keyed by the place's ID, so a re-read of the same place keeps its code and an open editor. */}
                    <For each={selected() ? [selected()!.place.id] : []}>
                      {(id) => {
                        const entry = () => places().find((item) => item.place.id === id) ?? selected()!;
                        const place = () => entry().place;
                        return (
                          <>
                            <p class="walk-eyebrow">Place {entry().number} of {places().length} · {rangeText(place())}</p>
                            <p class="place-title">
                              {place().title}
                              <Show when={changedSince(review(), "places", id)}>
                                {" "}
                                <ChangedTag />
                              </Show>
                            </p>
                            <PlaceText place={place()} whole />
                            <p class="place-evidence">{EVIDENCE[place().evidence.kind]} · <Inline text={place().evidence.detail} /></p>
                            <Show when={gapsOf(id)}>{(gaps) => <PlaceGaps gaps={gaps()} />}</Show>
                            <PlaceCode
                              store={props.store}
                              context={fileAt(placesPatchFiles(), place().path) ? 6 : 3}
                              id={`place-code-${runId}-${entry().number}`}
                              entry={entry()}
                              file={codeFile(place())}
                              onOpenInDiff={() => props.onOpenInDiff({ path: place().path, start: place().start_line, end: place().end_line })}
                            />
                            <For each={draftsAt(id)}>{(finding) => <DraftThread store={props.store} findingId={finding} />}</For>
                            <Show when={suggests(place())}>
                              <SuggestedComment
                                store={props.store}
                                place={place()}
                                side={sideOf(place())}
                                onAdded={(draft) => requestAnimationFrame(() => document.getElementById(`place-panel-${runId}`)?.querySelector<HTMLElement>(`[data-draft-id="${draft}"]`)?.focus())}
                              />
                            </Show>
                            <CommentHere
                              store={props.store}
                              place={place()}
                              side={sideOf(place())}
                              hasDrafts={draftCount(id) > 0}
                              onSaved={() => document.getElementById(`place-panel-${runId}`)?.focus()}
                            />
                          </>
                        );
                      }}
                    </For>
                    <Show when={places().length > 1}>
                      <button type="button" class="walk-link places-next" onClick={() => step(1)}>
                        Next: {nextPlace().number} · {nextPlace().place.title} <kbd>j</kbd>
                      </button>
                    </Show>
                  </div>
                </div>
              </Show>
              <Show when={testGaps()}>
                {(gaps) => (
                  <div class="walk-prose">
                    <TestGapsBlock
                      testGaps={gaps()}
                      places={overview().places}
                      headingId={`test-gaps-${runId}`}
                      onOpen={(button) => openView("test-gaps", button)}
                    />
                  </div>
                )}
              </Show>
            </FoldSection>
            <Show when={otherDrafts().length > 0}>
              <FoldSection
                part="other-drafts"
                runId={runId}
                title="Other draft comments"
                count={`${otherDrafts().length} · at no place to look`}
                open={sectionOpen("other-drafts")}
                onToggle={(open) => setSectionOpen("other-drafts", open)}
                class="walk-prose"
              >
                <For each={otherDrafts()}>{(finding) => <DraftThread store={props.store} findingId={finding} />}</For>
              </FoldSection>
            </Show>
            <Show when={showCalls() ? overview().flow : null}>
              {(flow) => (
                <FoldSection
                  part="calls"
                  runId={runId}
                  title={viewName("calls")}
                  count={flow().title}
                  openNote="click a call to see its line below"
                  open={sectionOpen("calls")}
                  onToggle={(open) => setSectionOpen("calls", open)}
                  class="walk-view"
                >
                  <FlowDiagram flow={flow()} onOpen={openLine} />
                </FoldSection>
              )}
            </Show>
            <FoldSection
              part="checked"
              runId={runId}
              title={`What ${TITLE} checked and didn't`}
              count={`Checked ${plural(overview().checked.length, "thing")} · ${overview().not_checked.length} not checked`}
              open={sectionOpen("checked")}
              onToggle={(open) => setSectionOpen("checked", open)}
              class="walk-prose"
            >
              <div class="walk-checks">
                <div>
                  <h4>Checked</h4>
                  <ul><For each={overview().checked}>{(item) => <li><CheckIcon /><span><Inline text={item} /></span></li>}</For></ul>
                </div>
                <div>
                  <h4>Didn't check</h4>
                  <ul data-kind="not">
                    <For each={overview().not_checked}>
                      {(item) => (
                        <li>
                          <span aria-hidden="true">–</span>
                          <span>
                            <Inline text={typeof item === "string" ? item : item.gap} />
                            <Show when={typeof item === "string" ? null : item.how}>
                              {(how) => <span class="walk-how"><span class="walk-eyebrow">To check:</span> <Inline text={how()} /></span>}
                            </Show>
                          </span>
                        </li>
                      )}
                    </For>
                  </ul>
                </div>
              </div>
            </FoldSection>
            <Show when={showCoChange()}>
              <FoldSection
                part="co-change"
                runId={runId}
                title={viewName("co-change")}
                count={plural(review().co_change.length, "file")}
                open={sectionOpen("co-change")}
                onToggle={(open) => setSectionOpen("co-change", open)}
                class="walk-prose"
              >
                <p>In git history, {plural(review().co_change.length, "file")} usually {review().co_change.length === 1 ? "changes" : "change"} with this PR's files, but this PR leaves {review().co_change.length === 1 ? "it" : "them"} alone:</p>
                <ul class="walk-co-change">
                  <For each={review().co_change}>
                    {(item) => <li><code>{item.path}</code> <span class="walk-muted">changed with {item.partner.split("/").at(-1)} in {Math.round(item.ratio * 100)}% of {plural(item.commits, "commit")}</span></li>}
                  </For>
                </ul>
              </FoldSection>
            </Show>
            <FoldSection
              part="layers"
              runId={runId}
              title="The change, layer by layer"
              count={`${plural(fileCount(), "file")} in ${plural(layers().length, "layer")} · ${layers().filter((entry) => isRead(entry.layer.id)).length} read`}
              open={sectionOpen("layers")}
              onToggle={(open) => setSectionOpen("layers", open)}
              bodyClass="walk-layers"
            >
              <Show when={connections()}>
                {(map) => (
                  <ConnectionsSummary connections={map()} headingId={`connections-${runId}`} onOpen={(button) => openView("connections", button)} />
                )}
              </Show>
              <For each={layers()}>
                {(entry) => (
                  <section class="walk-layer" data-layer={entry.layer.id} data-folded={folded(entry.layer) ? "" : undefined} aria-label={`Layer ${entry.number}: ${entry.layer.title}`}>
                    <Show
                      when={!folded(entry.layer)}
                      fallback={
                        <button type="button" class="walk-folded" aria-expanded="false" onClick={() => reopen(entry.layer.id, true)}>
                          <Show when={isRead(entry.layer.id)}><span class="walk-folded-check"><CheckIcon /></span></Show>
                          <span class="walk-eyebrow">Layer {entry.number} of {layers().length}</span>
                          <span class="walk-folded-title">{entry.layer.title}</span>
                          <span class="walk-muted">{plural(entry.files.length, "file")} · {isRead(entry.layer.id) ? "read" : HINT[entry.layer.read_hint]}</span>
                        </button>
                      }
                    >
                      <header class="walk-layer-head walk-prose">
                        <p class="walk-eyebrow">Layer {entry.number} of {layers().length} · {HINT[entry.layer.read_hint]}</p>
                        <h3>{entry.layer.title}</h3>
                        <p><Inline text={entry.layer.intent} /></p>
                      </header>
                      <For each={entry.files}>{(file) => <LayerFileView file={file} />}</For>
                      <div class="walk-layer-end walk-prose">
                        <button type="button" class="pt-button" onClick={() => toggleRead(entry.layer.id)}>
                          {isRead(entry.layer.id) ? `Layer ${entry.number} read · undo` : `Mark layer ${entry.number} read`}
                        </button>
                      </div>
                    </Show>
                  </section>
                )}
              </For>
            </FoldSection>
          </div>
        </div>
        <Show when={props.canDecide}>
          <DecideBar
            store={props.store}
            active={props.active}
            open={decideOpen() && !decideHidden()}
            onOpen={openDecide}
            onHide={() => setDecideHidden(true)}
            onEditDrafts={() => props.onShowDiff()}
          />
        </Show>
        <Show when={props.store.state.submitted}>
          {(text) => (
            <p class="decide-bar" role="status">
              Submitted. {TITLE} says: {text()}
            </p>
          )}
        </Show>
        <Show when={postedReview(props.store)}>
          {(submitted) => (
            <div class="decide-bar">
              <PostedMessage store={props.store} submitted={submitted()} />
            </div>
          )}
        </Show>
      </div>
    </div>
  );
}
