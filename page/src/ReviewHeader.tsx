import { createMemo, createSignal, For, onCleanup, Show } from "solid-js";
import { ArrowLeftIcon, Button, EllipsisIcon, IconButton, Menu, type MenuItem, createFeedback, createNarrowFold, FeedbackLine, type FeedbackResult } from "solid-ditto";
import { Details, providerName } from "./Details";
import { readPatch } from "./patch";
import { CallError } from "solid-ditto/plugin-page";
import type { Approval, Review, StatusReview } from "./protocol";
import type { ReviewMode } from "./review/OverviewReview";
import { REVIEW_VIEWS, viewHasData, viewListed, type ReviewViews } from "./review/views";
import type { PageStore } from "./store";
import { SinceImpactLine } from "./SinceImpact";
import { aiLabel, homePath, PROGRESS_TICK_MS, progressWords, recoveryWords, scopeWords, shortDate, shortSha, sizeWords, startedText, startOf } from "./text";

/** The header's width, in rem, below which Park, Rerun review, and Remove fold into its ⋯ menu, so a
 * narrow pane's header keeps to a few rows: 32rem, about the bar's buttons on two rows. */
const NARROW_HEADER_REM = 32;

/** "Review 2 · dc0c0bf · 3:12 PM": the version, the commit it reviewed, and when it ended or started. */
export function versionLabel(review: StatusReview, number: number): string {
  return [`Review ${number}`, shortSha(review.head_sha), shortDate(review.ended_at ?? review.started_at)].filter(Boolean).join(" · ");
}

/** Whether the open review offers Rerun review: the newest version of a PR's review, not running, not
 * declined, and with its repo, which a review stopped before it wrote run.json takes from another run
 * of its PR, as wooper-rerun does; the rerun reads the PR's head now. A review the agent declined
 * offers Review anyway in its body instead. */
export function rerunnable(store: PageStore): boolean {
  const review = store.entry();
  // A stalled review reruns too: wooper rerun stops it first.
  const idle = review?.outcome !== "running" || !!review?.progress?.stalled_since;
  return !!review && !review.local && !store.earlier() && idle && !review.skipped && review.repo !== null;
}

/** The pull request's page on GitHub: wooper-status's url, or for a review that has none, the
 * address GitHub gives the PR; null when the review names no repo. */
export function pullRequestUrl(review: Pick<StatusReview, "repo" | "pr" | "url">): string | null {
  return review.url ?? (review.repo ? `https://github.com/${review.repo}/pull/${review.pr}` : null);
}

type ApprovalOption = Approval["options"][number];

/**
 * An approval the review's agent waits on: a call its mode won't run on its own, at review_level ask,
 * or at auto on Devin, whose smart mode asks about such calls. It offers three answers, by the kind of
 * the agent's option, never its label: Approve runs the call once (allow_once), Reject rejects it once
 * and the agent goes on (reject_once), and Guide rejects it once and gives the agent your text as its
 * next message. Options that allow the call for the session or always are never offered, so an answer
 * here covers this one call alone. A request with no allow-once option offers Reject and Guide, and one
 * with neither says so. Each answer goes through Prompting Time's confirmation (answer-approval), which
 * shows the review, the call, the answer, and the guidance.
 */
function ApprovalBanner(props: {
  approval: Approval;
  /** Who asks: "The agent", the review's, or "The fix agent". */
  who: string;
  busy: boolean;
  /** Answers with `option`: `pending` while the call runs, then `done`, the button's words. */
  answer(pending: string, done: string, option: ApprovalOption, guidance?: string): void;
}) {
  const option = (kind: ApprovalOption["kind"]) => props.approval.options.find((o) => o.kind === kind) ?? null;
  const allow = () => option("allow_once");
  const reject = () => option("reject_once");
  const [guiding, setGuiding] = createSignal(false);
  const [guidance, setGuidance] = createSignal("");
  const send = () => {
    const chosen = reject();
    const text = guidance().trim();
    if (!chosen || !text || props.busy) return;
    props.answer("Sending your guidance…", "Rejected the call and sent your guidance", chosen, text);
  };
  return (
    <div class="w-banner w-approval" role="alert" aria-label={`${props.who} asks: ${props.approval.title}`}>
      <div class="w-approval-row">
        <span class="w-approval-call">
          <strong>{`${props.who} asks: ${props.approval.title}`}</strong>
          <Show when={props.approval.detail && props.approval.detail !== props.approval.title ? props.approval.detail : null}>
            {(detail) => <> · <code>{detail()}</code></>}
          </Show>
        </span>
        <Show
          when={allow() || reject()}
          fallback={<span class="w-approval-none">It offers no answer for this call alone, so Wooper can't answer it here.</span>}
        >
          <span class="w-banner-actions">
            <Show when={allow()}>
              {(o) => (
                <Button variant="primary" disabled={props.busy} onClick={() => props.answer("Approving the call…", "Approved the call", o())}>
                  Approve
                </Button>
              )}
            </Show>
            <Show when={reject()}>
              {(o) => (
                <>
                  <Button disabled={props.busy} onClick={() => props.answer("Rejecting the call…", "Rejected the call", o())}>
                    Reject
                  </Button>
                  <Button aria-expanded={guiding() ? "true" : "false"} disabled={props.busy} onClick={() => setGuiding(!guiding())}>
                    Guide
                  </Button>
                </>
              )}
            </Show>
          </span>
        </Show>
      </div>
      <Show when={guiding() && reject()}>
        <div class="w-approval-guide">
          <textarea
            class="w-textarea"
            aria-label="Your guidance to the agent"
            placeholder="What the agent should do instead. Rejects this call and sends your text to the agent as its next message."
            rows={3}
            value={guidance()}
            ref={(element: HTMLTextAreaElement) => requestAnimationFrame(() => element.focus())}
            onInput={(e) => setGuidance(e.currentTarget.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) {
                event.preventDefault();
                send();
              } else if (event.key === "Escape") {
                // Ahead of the walkthrough's Esc, which would close the open place.
                event.preventDefault();
                event.stopPropagation();
                setGuiding(false);
              }
            }}
          />
          <Button variant="primary" disabled={props.busy || !guidance().trim()} onClick={send}>
            Send guidance
          </Button>
        </div>
      </Show>
    </div>
  );
}

/**
 * The PR's own title as the review's heading, the line that always heads it, in its walkthrough and
 * its Diff alike, since the header sits above the part that scrolls; under it, as a row's details
 * line, where the review ran, for one on a provider, the PR as repo#123, which a click opens on
 * GitHub in the browser, its author, and its size; for local work, its repo, whether it took in
 * uncommitted changes, its size, and its checkout's path, the home folder as ~. It reads the
 * review as wooper-status lists it, else as wooper-show printed it, before the status arrives; a
 * review whose GitHub fetch failed has no title, and its PR heads it instead.
 */
function TitleRow(props: { store: PageStore; entry: StatusReview | null; onOpen(event: MouseEvent, url: string): void }) {
  const shown = () => {
    const place = props.store.place();
    const shown = props.store.state.shown;
    return place?.kind === "review" && shown?.run_id === place.runId ? shown : null;
  };
  const repo = () => props.entry?.repo ?? shown()?.run?.repo ?? null;
  const pr = () => props.entry?.pr ?? shown()?.run?.pr ?? null;
  const local = () => props.entry?.local ?? shown()?.run?.local ?? null;
  const title = () => props.entry?.title ?? shown()?.title ?? null;
  const author = () => props.entry?.author ?? shown()?.author ?? null;
  // wooper-status's count of the run's diff.patch, or the same count of the diff wooper-show printed.
  const size = createMemo(() => {
    const listed = props.entry ? sizeWords(props.entry) : null;
    const diff = shown()?.diff;
    if (listed || !diff) return listed;
    const files = readPatch(diff).files;
    return sizeWords({
      additions: files.reduce((sum, f) => sum + f.additions, 0),
      deletions: files.reduce((sum, f) => sum + f.deletions, 0),
      changed_files: files.length,
    });
  });
  const mark = () => (props.entry?.provider ? `Ran on ${providerName(props.entry.provider)}` : null);
  const name = () => repo()?.split("/").pop() ?? null;
  const sizeParts = () => size()?.split(" · ") ?? [];
  const localParts = () => [name(), local()!.snapshot ? "uncommitted changes" : null, ...sizeParts(), homePath(local()!.path, props.store.state.status?.home)];
  const prPart = () => {
    const url = pullRequestUrl({ repo: repo(), pr: pr()!, url: props.entry?.url ?? null });
    if (!url) return `${name()}#${pr()}`;
    return (
      <a class="w-link w-pr-link" href={url} title="Open the pull request on GitHub" onClick={(event) => props.onOpen(event, url)}>
        {name()}#{pr()}
      </a>
    );
  };
  return (
    <Show
      when={!local()}
      fallback={
        <div class="w-review-title">
          {/* Cut to one line in a narrow pane; the tooltip holds the whole title. */}
          <h1 title={title() ?? `${local()!.branch} · local work`}>{title() ?? `${local()!.branch} · local work`}</h1>
          {/* A checkout's path can be longer than a narrow pane: it is the last part, which drops out
              first, and the line's title holds it whole. */}
          <Details class="w-meta" mark={mark()} parts={localParts()} title={localParts().filter(Boolean).join(" · ")} />
        </div>
      }
    >
    <Show when={repo() !== null && pr() !== null}>
      <div class="w-review-title">
        <h1 title={title() ?? `${repo()}#${pr()}`}>{title() ?? `${repo()}#${pr()}`}</h1>
        <Details class="w-meta" mark={mark()} parts={[prPart(), author() ? `@${author()}` : null, ...sizeParts()]} />
      </div>
    </Show>
    </Show>
  );
}

/**
 * The open review's header, which Prompting Time drew itself before page protocol 2: its version and
 * the commit it reviewed, then the PR's title (TitleRow), its place in its stack, "Stack · 2 of 5",
 * which opens the stack's panel, the PR's other versions (an earlier one only shows, since only the newest
 * can be submitted), Park with Undo, which also stops a review that runs, Rerun review, then Remove, and
 * banners for a removed review, an earlier version, new commits since the review, or a rebase that changed no code, and
 * the re-review or follow-up queued for the PR, with when it starts and Start now. Each button
 * runs the manifest's action for the run. Under the bar, a line says at once what the pressed button
 * does, "Starting a rerun…", then what it did, "Started a rerun." or "Queued a rerun; it starts as a
 * slot frees.", since wooper rerun asks wooper run to start it now, or "Failed:" and why.
 * The buttons stay disabled while one runs and briefly after (PageStore.held).
 * It reads the review as wooper-status lists it, so it shows nothing until the status arrives or for
 * a review older than the 30 days wooper-status lists. For a review with an overview, `modes` adds
 * Walkthrough | Diff and the Views menu, and the since notice under the verdict says what the
 * new-commits banner would. Back to the list comes first, also before the status arrives.
 */
export function ReviewHeader(props: {
  store: PageStore;
  back: () => void;
  modes?: { mode: ReviewMode; onMode(mode: ReviewMode): void; views: ReviewViews };
  /** The review's place in its stack, "Stack · 2 of 5", which opens the stack's panel, or closes it. */
  stack?: { words: string; open: boolean; onOpen(from: HTMLElement): void };
}) {
  const store = props.store;
  const feedback = createFeedback();
  // Its own line, so opening the PR neither waits for nor holds the review's buttons.
  const opening = createFeedback();
  /** Asks Prompting Time to open the PR in the browser; the sandboxed page cannot follow a link itself. */
  const openPullRequest = (event: MouseEvent, url: string) => {
    event.preventDefault();
    void opening.run("Opening the pull request on GitHub…", async () => (await store.openUrl(url), {}));
  };
  const busy = () => store.held() || feedback.pending();
  const fit = createNarrowFold(NARROW_HEADER_REM);
  // A running review's progress counts on by the second while the review stays open.
  const [clock, setClock] = createSignal(Date.now());
  const ticking = setInterval(() => setClock(Date.now()), PROGRESS_TICK_MS);
  onCleanup(() => clearInterval(ticking));

  /** Says pending at once, runs task, then says what `said` makes of what it printed, or why it failed. */
  function run(pending: string, task: () => Promise<string>, said: (printed: string) => FeedbackResult) {
    if (store.heldNow()) return;
    void feedback.run(pending, async () => said(await task()));
  }

  // In a narrow header, the arrow alone.
  const back = () => (
    <Show
      when={!fit.narrow()}
      fallback={
        <IconButton class="w-back" label="Back to the list" onClick={() => props.back()}>
          <ArrowLeftIcon />
        </IconButton>
      }
    >
      <Button class="w-back" onClick={() => props.back()}>
        <ArrowLeftIcon />
        Back to the list
      </Button>
    </Show>
  );

  return (
    <Show
      when={store.entry()}
      fallback={
        <header class="w-review-header" ref={fit.observe} data-narrow={fit.narrow() ? "" : undefined}>
          <div class="w-review-header-bar">{back()}</div>
          <TitleRow store={store} entry={null} onOpen={openPullRequest} />
          <FeedbackLine line={opening.line()} held={false} />
        </header>
      }
    >
      {(review) => {
        const versions = () => store.versions();
        const number = () => versions().findIndex((r) => r.run_id === review().run_id) + 1;
        const newest = () => versions()[versions().length - 1] ?? review();
        const earlier = () => store.earlier();
        const running = () => review().outcome === "running";
        // A running review whose watchdog saw no activity for [review] stall_minutes (src/watch.rs).
        const stalled = () => running() && !!review().progress?.stalled_since;
        const stop = () => run("Stopping this review…", () => store.stop(), () => ({ text: "Stopped this review. The next round retries it, as any failed review." }));
        const problem = () => review().outcome === "failed" || review().outcome === "waiting";
        const removed = () => !earlier() && review().removed_by_user;
        const canRerun = () => rerunnable(store);
        // wooper park stops a review that runs, and Wooper starts no new review of the PR until Undo.
        // A PR GitHub merged or closed before its review started left nothing to park.
        // Local work has no PR for Park, Stop, or Rerun review to act on: Review again as a follow-up, or
        // review-local-work, reviews it again.
        // Remove only hides it from the lists, as for a PR's review.
        const local = () => !!review().local;
        const canPark = () => !local() && !earlier() && !removed() && review().submitted === null && review().outcome !== "not_reviewed";
        const canRemove = () => !earlier() && !running() && !removed();
        // Review again as a follow-up, for the newest finished review of local work: it reviews the same
        // checkout's work as it is now, judging this review's findings.
        const canFollowUp = () => local() && !earlier() && !removed() && review().outcome === "reviewed";
        const followUp = () =>
          run("Starting a follow-up review…", store.followUpLocal, () => ({
            text: "Started a follow-up review of the checkout's work as it is now, which checks this review's findings.",
          }));
        const newCommits = () =>
          !earlier() && !running() && review().head_sha !== null && review().pr_head_sha !== null && review().head_sha !== review().pr_head_sha;
        // A rebase that changed none of the PR's code carried the review to the PR's newest head.
        const rebased = () => (newCommits() && review().rebased?.head_sha === review().pr_head_sha ? review().rebased! : null);
        /** The Views menu: each view this review lists, on or off, and what it shows. */
        const viewItems = (views: ReviewViews): MenuItem[] => {
          const shown = store.state.review as Review;
          return REVIEW_VIEWS.filter((view) => viewListed(view, shown)).map((view) => ({
            value: view.id,
            label: view.name,
            description: viewHasData(view.id, shown) ? view.description : `${view.description} Nothing for this review.`,
            type: "checkbox" as const,
            checked: views.isOn(view.id),
          }));
        };
        // The review wooper show printed, for what the new commits change of it.
        const shownReview = () => (store.state.review?.run_id === review().run_id ? (store.state.review as Review) : null);
        // The approvals the review's agent waits on while it runs, each as the store holds it, so a
        // banner keeps the guidance being written while the store's other data changes. What the fix
        // agent asks waits in its chat (src/fixes.rs), which the Ask panel shows.
        const approvals = () => (earlier() ? [] : running() ? (review().progress?.approvals ?? []) : []);
        const rerun = () =>
          run("Starting a rerun…", store.rerun, (printed) => ({ text: startedText([startOf(printed)], "rerun") }));
        // A merged or closed PR takes no review, so its unposted banner offers only I posted it.
        const prOpen = () => review().pr_state !== "merged" && review().pr_state !== "closed";
        // Post review…: Prompting Time shows the review and confirms it first; a cancel says nothing.
        const postUnposted = () => {
          const id = review().run_id;
          if (store.heldNow()) return;
          void feedback.run("Posting the review…", async () => {
            try {
              await store.postUnposted(id);
              return { text: "Posted the review on GitHub." };
            } catch (e) {
              if (e instanceof CallError && e.failure.stage === "cancelled") return {};
              throw e;
            }
          });
        };
        const markPosted = () =>
          run("Recording that you posted it…", () => store.markPosted(review().run_id), () => ({ text: "Recorded that you posted the review on GitHub." }));
        // The re-review or follow-up queued for the PR, such as one a sync queued after new commits.
        const next = () => (earlier() ? null : review().next_review);
        const park = (undo: boolean) =>
          undo
            ? run("Unparking…", () => store.park(true), () => ({ text: "This pull request is no longer parked." }))
            : run("Parking this pull request…", () => store.park(), () => ({ text: "Parked this pull request." }));
        const remove = () => run("Removing this review from the list…", () => store.remove(), () => ({ text: "Removed this review from the list." }));
        // Rerun review stays a button in a narrow header when it is what to do next: after a failure or new commits.
        const rerunFirst = () => problem() || newCommits();
        const showRerun = () => canRerun() && !stalled();
        // In a narrow header, the review's other actions, as its ⋯ menu lists them.
        const folded = (): MenuItem[] => [
          ...(canPark() ? [review().hold === "parked" ? { value: "unpark", label: "Undo parking" } : { value: "park", label: "Park" }] : []),
          ...(showRerun() && !rerunFirst() ? [{ value: "rerun", label: "Rerun review" }] : []),
          ...(canFollowUp() ? [{ value: "follow-up", label: "Review again as a follow-up" }] : []),
          ...(canRemove() ? [{ value: "remove", label: "Remove" }] : []),
        ].map((item) => ({ ...item, disabled: busy() }));
        const onFolded = (value: string) => {
          if (value === "park" || value === "unpark") park(value === "unpark");
          else if (value === "rerun") rerun();
          else if (value === "follow-up") followUp();
          else if (value === "remove") remove();
        };
        return (
          <header class="w-review-header" ref={fit.observe} data-narrow={fit.narrow() ? "" : undefined}>
            <div class="w-review-header-bar">
              {back()}
              <Show when={versions().length > 1} fallback={<span class="w-hint">{versionLabel(review(), Math.max(number(), 1))}</span>}>
                <select
                  class="w-versions"
                  aria-label="Versions of this review"
                  value={review().run_id}
                  onChange={(e) => store.open(`/reviews/${e.currentTarget.value}`)}
                >
                  <For each={[...versions()].reverse()}>
                    {(version) => (
                      <option value={version.run_id} selected={version.run_id === review().run_id}>
                        {versionLabel(version, versions().indexOf(version) + 1)}
                      </option>
                    )}
                  </For>
                </select>
              </Show>
              <Show when={props.stack}>
                {(stack) => (
                  <button
                    type="button"
                    class="w-stack-chip"
                    aria-controls="stack-panel"
                    aria-expanded={stack().open ? "true" : "false"}
                    onClick={(event) => stack().onOpen(event.currentTarget)}
                  >
                    {stack().words}
                  </button>
                )}
              </Show>
              {/* The AI that ran the review, from its run.json, once wooper show printed this review. */}
              <Show when={aiLabel(store.state.review?.run_id === review().run_id ? store.state.review.agent : null)}>
                {(label) => <span class="w-hint w-review-ai">{label()}</span>}
              </Show>
              {/* What the review read, what changed since an earlier review or the whole PR, from its run.json. */}
              <Show when={scopeWords(store.state.review?.run_id === review().run_id ? store.state.review.scope : null)}>
                {(words) => <span class="w-hint w-review-scope">{words()}</span>}
              </Show>
              <span class="w-spacer" />
              <Show when={running() && !earlier() && !stalled()}>
                <span class="w-hint">
                  {review().progress ? progressWords(review().progress!, clock()) : `Reviewing… started ${shortDate(review().started_at)}`}
                </span>
              </Show>
              <Show
                when={!fit.narrow()}
                fallback={
                  <>
                    <Show when={canPark() && review().hold === "parked"}>
                      <span class="w-hint">Parked</span>
                    </Show>
                    <Show when={showRerun() && rerunFirst()}>
                      <Button variant="primary" disabled={busy()} onClick={rerun}>
                        Rerun review
                      </Button>
                    </Show>
                    <Show when={folded().length > 0}>
                      <Menu label="More actions for this review" icon={<EllipsisIcon />} items={folded()} onSelect={onFolded} />
                    </Show>
                  </>
                }
              >
                <Show when={canPark()}>
                  <Show when={review().hold === "parked"} fallback={
                      <Button disabled={busy()} onClick={() => park(false)}>
                        Park
                      </Button>
                    }
                  >
                    <span class="w-hint">Parked</span>
                    <Button disabled={busy()} onClick={() => park(true)}>
                      Undo
                    </Button>
                  </Show>
                </Show>
                <Show when={showRerun()}>
                  <Button variant={rerunFirst() ? "primary" : "plain"} disabled={busy()} onClick={rerun}>
                    Rerun review
                  </Button>
                </Show>
                <Show when={canFollowUp()}>
                  <Button disabled={busy()} onClick={followUp}>
                    Review again as a follow-up
                  </Button>
                </Show>
                <Show when={canRemove()}>
                  <Button disabled={busy()} onClick={remove}>
                    Remove
                  </Button>
                </Show>
              </Show>
              <Show when={props.modes}>
                {(modes) => {
                  const off = () => viewItems(modes().views).filter((item) => !item.checked).length;
                  return (
                    <div class="w-review-modes">
                      <div class="w-segmented review-modes" role="group" aria-label="Show the review as">
                        <Button aria-pressed={modes().mode === "diff" || modes().mode === "steps" ? "false" : "true"} onClick={() => modes().onMode("walkthrough")}>
                          Walkthrough
                        </Button>
                        <Button aria-pressed={modes().mode === "diff" ? "true" : "false"} onClick={() => modes().onMode("diff")}>
                          Diff
                        </Button>
                        <Button aria-pressed={modes().mode === "steps" ? "true" : "false"} onClick={() => modes().onMode("steps")}>
                          Steps
                        </Button>
                      </div>
                      <Menu
                        label="Views in reviews"
                        text={off() > 0 ? `Views · ${off()} off` : "Views"}
                        items={viewItems(modes().views)}
                        closeOnSelect={false}
                        onSelect={(id) => {
                          const view = REVIEW_VIEWS.find((item) => item.id === id);
                          if (view) modes().views.setOn(view.id, !modes().views.isOn(view.id));
                        }}
                      />
                    </div>
                  );
                }}
              </Show>
            </div>
            <TitleRow store={store} entry={review()} onOpen={openPullRequest} />
            <Show when={stalled() && !earlier() && !local() ? review().progress : null}>
              {(progress) => (
                <div class="w-banner w-stalled" role="alert">
                  <span>
                    <strong>{progressWords(progress(), clock())}</strong>
                    <Show when={recoveryWords(progress())}>{(words) => <> · {words()}</>}</Show>
                    <Show when={!progress().offline && progress().recoveries_left === 0}> · Wooper won't restart it again on its own</Show>
                  </span>
                  <span class="w-banner-actions">
                    <Button disabled={busy()} onClick={stop}>
                      Stop
                    </Button>
                    <Button variant="primary" disabled={busy()} onClick={rerun}>
                      Rerun review
                    </Button>
                  </span>
                </div>
              )}
            </Show>
            {/* Each approval the review's agent waits on (src/answer.rs): Approve, Reject, or Guide
                answers it, and the agent goes on. */}
            <For each={approvals()}>
              {(approval) => (
                <ApprovalBanner
                  approval={approval}
                  who="The agent"
                  busy={busy()}
                  answer={(pending, done, option, guidance) => {
                    if (store.heldNow()) return;
                    void feedback.run(pending, async () => {
                      try {
                        // wooper approval prints the agent's label for the option, such as Devin's
                        // "Allow"; the line says it in the button's word instead.
                        await store.answerApproval(approval.id, option.option_id, guidance);
                        return { text: `${done}: ${approval.title}.` };
                      } catch (e) {
                        // Cancelling the confirmation is a choice, not a failure: the request waits on.
                        if (e instanceof CallError && e.failure.stage === "cancelled") return {};
                        throw e;
                      }
                    });
                  }}
                />
              )}
            </For>
            {/* wooper-submit pushed the fixes, then GitHub refused the review, so submit.json still
                says posting and no submit pushes them again. */}
            <Show when={store.state.shown?.run_id === review().run_id ? store.state.shown.unposted : null}>
              {(unposted) => (
                <div class="w-banner" role="alert">
                  <div class="w-banner-text">
                    <strong>Fixes pushed, review not posted</strong> · Wooper pushed the fixes to the PR's branch, then GitHub refused the review
                    {unposted().error ? ":" : "."}
                    <Show when={unposted().error}>{(error) => <pre class="w-log">{error()}</pre>}</Show>
                    <Show when={prOpen()} fallback="If you posted your review on GitHub yourself, press I posted it.">
                      Post the review from here, or if you posted it on GitHub yourself, press I posted it.
                    </Show>{" "}
                    Wooper won't submit it again, since that would push the fixes twice.
                  </div>
                  <span class="w-banner-actions">
                    <Show when={prOpen()}>
                      <Button variant="primary" disabled={busy()} onClick={postUnposted}>
                        Post review…
                      </Button>
                    </Show>
                    <Button disabled={busy()} onClick={markPosted}>
                      I posted it
                    </Button>
                  </span>
                </div>
              )}
            </Show>
            <Show when={removed()}>
              <div class="w-banner" role="note">
                <span>
                  <strong>Removed from your lists</strong> · its files stay on disk.
                </span>
                <Button
                  disabled={busy()}
                  onClick={() => run("Restoring this review to the list…", () => store.remove(true), () => ({ text: "Restored this review to the list." }))}
                >
                  Restore
                </Button>
              </div>
            </Show>
            <Show when={earlier()}>
              <div class="w-banner" role="note">
                <span>
                  Review {number()} of {versions().length}, read-only: only the newest review can be submitted.
                </span>
                <Button onClick={() => store.open(`/reviews/${newest().run_id}`)}>Open review {versions().length}</Button>
              </div>
            </Show>
            <Show when={shownReview()?.base_change}>
              {(note) => (
                <div class="w-banner" role="note">
                  <span>{note()}</span>
                </div>
              )}
            </Show>
            <Show when={shownReview()?.environment_generated}>
              {(note) => (
                <div class="w-banner" role="note">
                  <span>{note()}</span>
                </div>
              )}
            </Show>
            <Show when={rebased() && !props.modes}>
              <div class="w-banner" role="note">
                <span>
                  <Show
                    when={rebased()?.beside?.length}
                    fallback={<strong>Rebased, no code change</strong>}
                  >
                    {(count) => (
                      <strong>
                        Rebased; the base changed code beside {count()} {count() === 1 ? "hunk" : "hunks"} (
                        {rebased()!.beside!.map((b) => `${b.path}:${b.line}`).join(", ")}), where no finding or comment is
                      </strong>
                    )}
                  </Show>{" "}
                  · this review of {shortSha(review().head_sha)} still applies at {shortSha(review().pr_head_sha)}, where Submit
                  posts it.
                </span>
              </div>
            </Show>
            <Show when={newCommits() && !rebased() && !props.modes}>
              <div class="w-banner" role="note">
                <div class="w-banner-text">
                  <strong>New commits since this review</strong> · it reviewed {shortSha(review().head_sha)}; the pull request is at{" "}
                  {shortSha(review().pr_head_sha)}.
                  <Show when={shownReview()?.since_impact}>
                    {(impact) => (
                      <SinceImpactLine
                        store={store}
                        review={shownReview()!}
                        impact={impact()}
                        rerun={canRerun() ? { disabled: busy(), onClick: rerun } : undefined}
                      />
                    )}
                  </Show>
                </div>
              </div>
            </Show>
            <Show when={next()}>
              {(queued) => (
                <div class="w-banner" role="note">
                  <span>
                    <strong>{queued().words.charAt(0).toUpperCase() + queued().words.slice(1)}</strong> · it reviews the pull
                    request at {shortSha(queued().head_sha)}.
                  </span>
                  <Show when={queued().can_start}>
                    <Button
                      disabled={busy()}
                      onClick={() => {
                        const kind = queued().kind;
                        run(`Starting the ${kind}…`, store.startNow, (printed) => ({ text: startedText([startOf(printed)], kind) }));
                      }}
                    >
                      Start now
                    </Button>
                  </Show>
                </div>
              )}
            </Show>
            <FeedbackLine line={feedback.line()} held={busy()} />
            <FeedbackLine line={opening.line()} held={false} />
          </header>
        );
      }}
    </Show>
  );
}
