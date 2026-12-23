import { createMemo, createSignal, Errored, For, Show, untrack } from "solid-js";
import { Button, ChevronsLeftIcon, ChevronsRightIcon, Diff, IconButton, type DiffLineAnnotation } from "solid-ditto";
import type { JSX } from "@solidjs/web";
import { DraftThread } from "./DraftThread";
import { createCodeRegions } from "./CodeRegions";
import { createMoreLines, MoreLinesBar } from "./MoreLines";
import { hunkWindows } from "./lineWindows";
import { highlighterProblem } from "./highlighter";
import { createNarrowFold } from "./narrowFold";
import { readPatch, showsLine, type PatchFile } from "./patch";
import { createSameMemo } from "./same";
import { createDecision, OWN_PR, SubmitRefusal } from "./decision";
import { MessageMarkers, pendingOn, PendingDraft, useDraftView } from "./review/answerDrafts";
import { PostedMessage, postedReview } from "./PostedMessage";
import type { Finding, Review } from "./protocol";
import { draftFindings, type PageStore } from "./store";
import { provideHidden } from "./review/find";
import { OverviewProblems } from "./review/OverviewProblems";
import { ExplainRow, ExplainScope } from "./review/CodeExplain";
import { draftText, drawnLines } from "./review/findText";
import { FixesLine } from "./review/Fixes";
import { TITLE, verdictText } from "./text";

/** Lines of a file the Diff opens at, scrolled into view and highlighted, such as a place to look's;
 * with `old`, lines the change removed, by their number in the old file. */
export type DiffLines = { path: string; start: number; end: number; old?: boolean };

/** The review's width, in rem, below which its list of files folds to a rail: the list's 16rem beside
 * a 32rem diff, enough for a draft comment's prose under a line. */
const NARROW_REVIEW_REM = 48;

/**
 * A review run as the agreed mock draws it: the PR's diff, one file at a time, with Whooper's
 * findings as draft comments under their lines, and one bar that submits them as one GitHub review.
 * For a review with an overview, this is its Diff, with `top`, the verdict banner and the since
 * notice, in place of the line that says Whooper's reason. The list of files folds to a rail while the
 * review is too narrow for it beside the diff, as with the Ask panel open in a small window.
 */
export function ReviewScreen(props: { store: PageStore; top?: JSX.Element; openAt?: DiffLines | null }) {
  const store = props.store;
  // Read once, as the Diff opens: its file is the one chosen, and its lines scroll into view.
  const openAt = untrack(() => props.openAt ?? null);
  // The lines the Diff shows and highlights: Open in Diff's, then each caller an explanation links to.
  const [shownAt, setShownAt] = createSignal<DiffLines | null>(openAt);
  const review = () => store.state.review as Review;
  // A live re-read parses the patch again; each file that didn't change keeps its objects, so its
  // diff isn't drawn again, which would scroll its long lines back to their start.
  const read = createSameMemo(() => readPatch(review().patch));
  const files = () => read().files;
  const findings = () => draftFindings(review());
  // The layout the user picked, else unified while the pane is too narrow for two columns of code.
  const [picked, setLayout] = createSignal<"split" | "unified" | null>(null);
  const layout = () => picked() ?? (fit.narrow() ? "unified" : "split");
  const [chosen, setChosen] = createSignal<string | null>(openAt?.path ?? null);
  const showLines = (lines: DiffLines) => {
    setChosen(lines.path);
    setShownAt({ ...lines });
  };
  // PROTOTYPE (answerDrafts.tsx): a draft's place link in the Ask panel shows its line here, or puts
  // the focus in the review message's box.
  let root: HTMLDivElement | undefined;
  useDraftView(store, {
    reveal(place) {
      if (place.kind === "line") showLines({ path: place.path, start: place.line, end: place.line, old: place.side === "LEFT" });
      else {
        const box = root?.querySelector<HTMLInputElement>(".w-message");
        box?.scrollIntoView?.({ block: "nearest" });
        box?.focus();
      }
      return true;
    },
  });
  // The file chosen in the list, or else the first with a finding, or else the first.
  const file = createMemo(() => {
    const all = files();
    const firstWithFinding = all.find((f) => findings().some((finding) => finding.path === f.path));
    return all.find((f) => f.path === chosen()) ?? firstWithFinding ?? all[0];
  });
  const findingsIn = (path: string) => findings().filter((f) => f.path === path);
  // Comments whose file the patch does not have, which no file of the diff can show.
  const elsewhere = () => findings().filter((f) => !files().some((file) => file.path === f.path));
  // Too narrow for the list beside the diff, as when the Ask panel opens in a small window, the list
  // folds to a rail that a click unfolds.
  const fit = createNarrowFold(NARROW_REVIEW_REM);
  let pane: HTMLDivElement | undefined;
  // For the find bar: the files the Diff doesn't show, their path, lines, and draft comments, before or
  // after the one it shows, as the list orders them; a match in one opens its file.
  provideHidden(() => {
    const all = files();
    const at = all.findIndex((f) => f.path === file()?.path);
    return all.flatMap((f, index) =>
      index === at
        ? []
        : [{
            at: pane,
            edge: index < at ? ("start" as const) : ("end" as const),
            texts: [f.path, ...drawnLines(f.diff, layout()), ...findingsIn(f.path).map((finding) => draftText(review(), finding))],
            reveal: () => setChosen(f.path),
          }],
    );
  });

  return (
    <div
      class="w-review"
      ref={(element: HTMLDivElement) => {
        root = element;
        fit.observe(element);
      }}
    >
      <header class="w-header">
        {/* The PR's title, link, author, and size head the review's header (ReviewHeader's TitleRow). */}
        <p class="w-meta w-title">
          <Show when={!props.top}>Whooper suggests: {verdictText(review().findings.approval.verdict)}</Show>
        </p>
        <div class="w-segmented" role="group" aria-label="Diff layout">
          <Button aria-pressed={layout() === "split" ? "true" : "false"} onClick={() => setLayout("split")}>
            Split
          </Button>
          <Button aria-pressed={layout() === "unified" ? "true" : "false"} onClick={() => setLayout("unified")}>
            Unified
          </Button>
        </div>
      </header>
      <Show
        when={props.top}
        fallback={
          <p class="w-summary">
            <strong>Whooper</strong>{" "}
            {review().findings.status === "skipped" ? `skipped this review: ${review().findings.skip_reason}` : review().findings.approval.reason}
          </p>
        }
      >
        {props.top}
      </Show>
      {/* A review whose overview Whooper dropped whole opens here, not on a walkthrough: say why. */}
      <Show when={props.top ? null : review().overview_dropped}>
        {(why) => (
          <p class="w-hint" role="note">
            {TITLE} dropped this review's overview, so it has no walkthrough: {why()}.
          </p>
        )}
      </Show>
      {/* Each candidate the review left out that Whooper skipped, as it broke the schema; the walkthrough says it too. */}
      <Show when={!props.top}>
        <OverviewProblems problems={review().dropped_problems} />
      </Show>
      <div class="w-body" data-rail={fit.folded() ? "" : undefined}>
        <Show
          when={!fit.folded()}
          fallback={
            <button type="button" class="w-file-rail" aria-expanded="false" title="Show the changed files" onClick={fit.open}>
              <ChevronsRightIcon />
              <span class="w-file-rail-label">
                {files().length} files · {findings().length} comments
              </span>
            </button>
          }
        >
          <FileList files={files()} selected={file()?.path} findingsIn={findingsIn} onSelect={setChosen} onFold={fit.narrow() ? fit.close : undefined} />
        </Show>
        <div class="w-files-pane" ref={(element: HTMLDivElement) => (pane = element)}>
          <Show when={read().problem}>{(problem) => <DiffProblem problem={problem()} patch={review().patch} />}</Show>
          <Show when={elsewhere().length > 0}>
            <section class="w-card" aria-label="Comments on files outside the diff">
              <header class="w-card-header">Comments on files the diff does not change</header>
              {/* By ID, since a new read of the review brings new objects for the same comments, and each card keeps its editor. */}
              <For each={elsewhere().map((f) => f.id)}>{(id) => <DraftThread store={store} findingId={id} />}</For>
            </section>
          </Show>
          <ExplainScope value={{ open: showLines }}>
            <Show when={file()}>
              {(f) => (
                <FileCard
                  store={store}
                  file={f()}
                  findings={findingsIn(f().path)}
                  layout={layout()}
                  patch={review().patch}
                  target={f().path === shownAt()?.path ? { start: shownAt()!.start, end: shownAt()!.end, old: shownAt()!.old } : null}
                />
              )}
            </Show>
          </ExplainScope>
        </div>
      </div>
      <Show when={!store.isLocal()}>
        <SubmitBar store={store} />
      </Show>
    </div>
  );
}

function FileList(props: {
  files: PatchFile[];
  selected: string | undefined;
  findingsIn: (path: string) => Finding[];
  onSelect: (path: string) => void;
  /** Folds the list to its rail again, while the review is too narrow for both. */
  onFold?: () => void;
}) {
  const comments = () => props.files.reduce((sum, f) => sum + props.findingsIn(f.path).length, 0);
  // Files under a heading for their folder, folders in the order the patch first names them.
  const folders = createMemo(() => {
    const byFolder = new Map<string, PatchFile[]>();
    for (const f of props.files) {
      const folder = f.path.slice(0, f.path.lastIndexOf("/") + 1);
      byFolder.set(folder, [...(byFolder.get(folder) ?? []), f]);
    }
    return [...byFolder].map(([folder, files]) => ({ folder, files }));
  });
  return (
    <nav class="w-file-list" aria-label="Changed files">
      <p class="w-file-list-head">
        <span>{props.files.length} files</span>
        <span>{comments()} comments</span>
        <Show when={props.onFold}>
          {(fold) => (
            <IconButton class="w-file-list-fold" label="Fold the changed files" onClick={() => fold()()}>
              <ChevronsLeftIcon />
            </IconButton>
          )}
        </Show>
      </p>
      <For each={folders()}>
        {(group) => (
          <>
            <Show when={group.folder}>
              <p class="w-file-dir">{group.folder}</p>
            </Show>
            <ul>
              <For each={group.files}>
                {(f) => (
                  <li>
                    <button
                      type="button"
                      class="w-file"
                      aria-current={props.selected === f.path ? "true" : undefined}
                      title={f.path}
                      onClick={() => props.onSelect(f.path)}
                    >
                      <span class="w-file-status">{f.status}</span>
                      <span class="w-file-name">{f.path.slice(group.folder.length)}</span>
                      <span class="w-file-counts">
                        <Show when={props.findingsIn(f.path).length > 0}>
                          <span class="w-file-comments">{props.findingsIn(f.path).length}</span>
                        </Show>
                        +{f.additions} −{f.deletions}
                      </span>
                    </button>
                  </li>
                )}
              </For>
            </ul>
          </>
        )}
      </For>
    </nav>
  );
}

/** An annotation of the Diff: a draft comment, by its finding's ID, the bar of the hidden lines from line `more`, Explain this code's row, by its unit's key, or a pending draft from an Ask answer, by its number. */
type Note = string | { more: number } | { explain: string } | { pending: number };

function FileCard(props: { store: PageStore; file: PatchFile; findings: Finding[]; layout: "split" | "unified"; patch: string; target: { start: number; end: number; old?: boolean } | null }) {
  let card: HTMLElement | undefined;
  const more = createMoreLines({
    store: props.store,
    path: () => props.file.path,
    file: () => props.file.diff,
    start: hunkWindows,
    context: 3,
    root: () => card,
  });
  // Each annotation's metadata is the finding's ID, a string, which Pierre compares by value, so
  // a drafts change does not rebuild a thread; the thread reads the finding from the store. The same
  // lines keep the same array, so a re-read or a draft's edit doesn't draw the diff again. A bar of
  // hidden lines between two hunks sits under the last line above it.
  const regions = createCodeRegions({
    path: () => props.file.path,
    file: () => more.file() ?? props.file.diff,
    keep: () => props.findings.filter((f) => f.side !== "LEFT").map((f) => f.line),
    target: () => props.target,
    root: () => card,
  });
  const annotations = createSameMemo((): DiffLineAnnotation<Note>[] => [
    ...regions.explainLines().map(({ line, key }): DiffLineAnnotation<Note> => ({ side: "additions", lineNumber: line, metadata: { explain: key } })),
    ...props.findings
      .filter((f) => showsLine(props.file, f))
      .map((f): DiffLineAnnotation<Note> => ({ side: f.side === "LEFT" ? "deletions" : "additions", lineNumber: f.line, metadata: f.id })),
    ...more.between().map((gap): DiffLineAnnotation<Note> => ({ side: "additions", lineNumber: gap.from - 1, metadata: { more: gap.from } })),
    ...pendingOn(props.store, props.file.path).map((d): DiffLineAnnotation<Note> => ({ side: d.side === "LEFT" ? "deletions" : "additions", lineNumber: d.line, metadata: { pending: d.n } })),
  ]);
  const offLine = () => props.findings.filter((f) => !showsLine(props.file, f));
  return (
    // Pierre's own header names the file and counts its lines.
    <article class="w-card" aria-label={props.file.path} data-path={props.file.path} tabindex="-1" ref={(element: HTMLElement) => { card = element; }}>
      <Show when={offLine().length > 0}>
        <div class="w-off-line">
          <p class="w-hint">Comments on lines the diff does not show:</p>
          <For each={offLine().map((f) => f.id)}>{(id) => <DraftThread store={props.store} findingId={id} />}</For>
        </div>
      </Show>
      <regions.Bar />
      <Show when={more.top()}>{(gap) => <MoreLinesBar more={more} gap={gap()} />}</Show>
      {/* A diff that fails to draw says why, in place of a blank card; an uncaught error in Solid 2.0 would also stop every update in the page. */}
      {/* Pierre draws nothing, and throws nothing, when its highlighter can't load. */}
      <Show when={highlighterProblem()} fallback={
        <Errored fallback={(error) => <DiffProblem problem={`${props.file.path} could not be drawn (${errorText(error())})`} patch={props.patch} />}>
          <Diff<Note>
            file={more.file() ?? props.file.diff}
            layout={props.layout}
            annotations={annotations()}
            annotationKey={(annotation) => {
              const note = annotation.metadata;
              return typeof note === "string" ? note : "explain" in note ? `explain:${note.explain}` : "pending" in note ? `pending:${note.pending}:${annotation.side}:${annotation.lineNumber}` : `more:${note.more}`;
            }}
            renderAnnotation={(annotation) => {
              const note = untrack(annotation).metadata;
              if (typeof note === "string") return <DraftThread store={props.store} findingId={note} />;
              if ("pending" in note) return <PendingDraft store={props.store} n={note.pending} />;
              if ("explain" in note) return <Show when={regions.explainUnit(note.explain)}>{(unit) => <ExplainRow store={props.store} unit={unit()} />}</Show>;
              return <Show when={more.gapAt(note.more)}>{(gap) => <MoreLinesBar more={more} gap={gap()} />}</Show>;
            }}
            target={regions.target()}
            css={regions.css()}
            separators={regions.separators()}
            folds={regions.folds()}
            onFoldClick={regions.onFoldClick}
            highlights={regions.highlights()}
            onTokenClick={regions.onTokenClick}
          />
        </Errored>
      }>
        {(problem) => <DiffProblem problem={problem()} patch={props.patch} reload />}
      </Show>
      <Show when={more.bottom()}>{(gap) => <MoreLinesBar more={more} gap={gap()} />}</Show>
    </article>
  );
}

const errorText = (error: unknown) => (error instanceof Error ? error.message : String(error));

/**
 * Says why the diff can't show the patch, or part of it, and shows the patch as Whooper saved it, in place of a blank diff.
 * With `reload`, for a page whose files changed since it opened, it offers to load the page again.
 */
function DiffProblem(props: { problem: string; patch: string; reload?: boolean }) {
  return (
    <section class="w-card w-diff-problem" role="alert" aria-label="Couldn't show the diff">
      <p class="w-error">Couldn't show the diff: {props.problem}.</p>
      {/* Prompting Time opens the review again when the page loads again. */}
      <Show when={props.reload}>
        <p>
          <Button onClick={() => location.reload()}>Reload the page</Button>
        </p>
      </Show>
      <Show when={props.patch.trim() !== ""} fallback={<p class="w-hint">The patch is empty.</p>}>
        <p class="w-hint">The patch as Whooper saved it:</p>
        <pre class="w-log w-raw-patch" tabindex="0" aria-label="The raw patch">
          {props.patch}
        </pre>
      </Show>
    </section>
  );
}

function SubmitBar(props: { store: PageStore }) {
  const store = props.store;
  const decision = createDecision(store);
  const { event, withFixes, busy, error } = decision;
  const locked = () => store.locked();

  return (
    <section class="w-submit" aria-label="Submit review">
      {/* Once the review is on GitHub, the bar shows it, with its message to edit, in place of the
          decision's counts and controls. */}
      <Show when={!postedReview(store)} fallback={<PostedMessage store={store} submitted={postedReview(store)!} />}>
        <span>{decision.counts()}</span>
        <span class="w-radios" role="radiogroup" aria-label="Review">
          <label>
            <input type="radio" name="event" checked={event() === "COMMENT"} disabled={busy() || locked()} onChange={() => decision.choose("COMMENT")} />
            Comment
          </label>
          <Show when={!decision.ownPr()} fallback={<span class="w-hint">{OWN_PR}</span>}>
            <label>
              <input type="radio" name="event" checked={event() === "APPROVE"} disabled={busy() || locked()} onChange={() => decision.choose("APPROVE")} />
              Approve
            </label>
          </Show>
        </span>
        <Show when={decision.fixable()}>
          <span class="w-radios">
            <label>
              <input type="checkbox" checked={withFixes()} disabled={busy() || locked()} onChange={(e) => decision.commitFixes(e.currentTarget.checked)} />
              {decision.fixesLabel()}
            </label>
          </span>
        </Show>
        <input
          class="w-message"
          aria-label="Review message"
          placeholder={decision.placeholder()}
          value={decision.message()}
          disabled={locked()}
          onInput={(e) => decision.typeMessage(e.currentTarget.value)}
          onChange={() => decision.saveMessage()}
        />
        {/* A refusal's own buttons stand in for Submit review; changing the choice clears it. */}
        <Show when={!decision.offersWayPast()}>
          <Button variant="primary" disabled={busy() || store.held() || locked() || decision.nothing()} onClick={() => decision.submit()}>
            {busy() ? "Submitting…" : "Submit review"}
          </Button>
        </Show>
        <SubmitRefusal store={store} decision={decision} class="w-submit-line" />
        <MessageMarkers store={store} />
        <FixesLine store={store} />
      </Show>
      <Show when={store.state.draftsSaid}>
        {(text) => (
          <p class="w-hint w-submit-line" role="status">
            {text()}
          </p>
        )}
      </Show>
      <Show when={error()}>
        <p class="w-error w-submit-line" role="alert">
          {error()}
        </p>
      </Show>
    </section>
  );
}
