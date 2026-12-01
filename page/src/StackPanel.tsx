import { createEffect, createMemo, createSignal, For, onSettled, Show, untrack } from "solid-js";
import { Button, ChevronsRightIcon, IconButton, StatusDot } from "@prompting-time/ui";
import { createFeedback, FeedbackLine } from "./feedback";
import type { Dot, ListStack } from "./protocol";
import { ACTIONS, failedWords, GROUPS, leftWords, whatOf, type ListFilters } from "./Reviews";
import { ResizeHandle } from "./review/Ask";
import { askWidth, fitAskWidth } from "./review/askWidth";
import type { Outcome, PageStore } from "./store";
import { plural, sizeWords } from "./text";

/** The list a stack is in: Reviews', with the reviews whooper request queued, or Past reviews'. Each
 * list finds its own stacks among its own PRs (whooper reviews). */
export type StackList = "reviews" | "past";

/**
 * Which stack's panel shows, if any, kept by the app so the panel stays open while the user opens
 * one review of the stack after another. `open` focuses the panel's open review, or its first PR;
 * `close` gives the focus back to the control that opened it, when that still shows.
 */
export function createStackPanel() {
  const [shown, setShown] = createSignal<{ list: StackList; id: string } | null>(null);
  // Bumped each time the panel opens, for it to take the focus.
  const [focusing, setFocusing] = createSignal(0);
  // Plain copies, which a click handler reads at once, since a signal's write shows only at its next flush.
  let now: { list: StackList; id: string } | null = null;
  let opener: HTMLElement | null = null;
  const close = (giveFocusBack = true) => {
    if (now === null) return;
    now = null;
    setShown(null);
    if (giveFocusBack && opener?.isConnected) opener.focus();
    opener = null;
  };
  const open = (list: StackList, id: string, from: HTMLElement | null = null) => {
    now = { list, id };
    opener = from;
    setShown(now);
    setFocusing((n) => n + 1);
  };
  return {
    shown,
    focusing,
    /** Whether the panel shows the stack `id` of `list`. */
    isOpen: (list: StackList, id: string) => shown()?.list === list && shown()?.id === id,
    /** Whether the panel shows any stack, read at once. */
    openNow: () => now !== null,
    open,
    /** Opens the stack's panel, or closes it when it shows that stack. */
    toggle(list: StackList, id: string, from: HTMLElement) {
      if (now?.list === list && now.id === id) close();
      else open(list, id, from);
    },
    close,
  };
}

export type StackPanelState = ReturnType<typeof createStackPanel>;

/** One PR of a stack, as its panel shows it. */
interface Member {
  /** The review's run ID, or for a PR whooper request queued with no review yet, request:owner/repo#123. */
  key: string;
  stack: ListStack;
  title: string;
  author: string | null;
  /** The PR as repo#123, which links to it on GitHub. */
  ref: string;
  url: string | null;
  /** The review's route; null for a queued PR, whose title opens it on GitHub. */
  route: string | null;
  /** Its section's name, as the lists say its status, beside the section's dot. */
  status: string;
  dot: Dot;
  size: string | null;
  /** What the review says in one sentence: why its verdict is what it is, why the agent didn't
   * review the PR, what stopped it, or how a queued review starts. */
  reason: string | null;
  /** "2 draft comments", for a review with findings. */
  drafts: string | null;
  /** Whether an action fits it, so the list can select it. */
  selectable: boolean;
  /** Whether Rerun fits it. */
  rerun: boolean;
  running: boolean;
}

/** The PRs of stack `id` in `list`, bottom first, as whooper reviews lists them: every one, whatever
 * the list's search and span show, since each list finds its stacks among the PRs it lists. */
function membersOf(store: PageStore, list: StackList, id: string): Member[] {
  const listed = store.state.listed;
  if (!listed) return [];
  const reviews: Member[] = listed.reviews
    .filter((review) => review.stack?.id === id && (list === "past" ? review.item === null : review.item !== null))
    .map((review) => {
      const item = review.item;
      const actions = item?.actions ?? [];
      const reviewed = review.outcome === "reviewed" && !review.skipped;
      return {
        key: review.run_id,
        stack: review.stack!,
        title: item?.title ?? review.title ?? `${review.repo ?? ""}#${review.pr}`,
        author: review.author,
        ref: `${(review.repo ?? "").split("/").pop()}#${review.pr}`,
        url: review.url,
        route: `/reviews/${review.run_id}`,
        status: item ? (GROUPS.find((group) => group.id === item.group)?.title ?? item.group) : "Removed",
        dot: item?.dot ?? "idle",
        size: sizeWords(review),
        reason: review.not_reviewed_reason || review.verdict_reason || review.cause?.summary || null,
        drafts: reviewed ? plural(review.findings, "draft comment") : null,
        selectable: list === "past" || actions.length > 0 || review.skipped_by_user,
        rerun: actions.includes("retry"),
        running: review.outcome === "running",
      };
    });
  const requests: Member[] =
    list === "past"
      ? []
      : (listed.requests ?? [])
          .filter((request) => request.stack?.id === id)
          .map((request) => ({
            key: `request:${request.repo}#${request.pr}`,
            stack: request.stack!,
            title: request.title ?? `${request.repo}#${request.pr}`,
            author: request.author,
            ref: `${request.repo.split("/").pop()}#${request.pr}`,
            url: request.url,
            route: null,
            status: GROUPS.find((group) => group.id === "reviewing")!.title,
            dot: "idle",
            size: sizeWords(request),
            reason: request.words ?? (request.runs_now ? "Review starting…" : "Queued · next round"),
            drafts: null,
            selectable: false,
            rerun: false,
            running: false,
          }));
  return [...reviews, ...requests].sort((a, b) => a.stack.position - b.stack.position);
}

const typing = (event: KeyboardEvent) =>
  event.target instanceof HTMLElement && (event.target.isContentEditable || ["INPUT", "TEXTAREA", "SELECT"].includes(event.target.tagName));

/**
 * The panel at the right that shows one stack of PRs whole, bottom first, which a stack's header in
 * a list, or the Stack chip of an open review in a stack, opens: per PR its place, "2 of 5", its title,
 * which opens its review, or a queued PR on GitHub, its author, its status as its section names it,
 * its size, its draft comments, its repo#123, which opens it on GitHub, and the review's reason in one
 * sentence. The open review's PR is marked, and the panel stays open as the user opens one review
 * after another. With the focus in the panel, j and k move it to the next and previous PR, Enter
 * opens it, and Esc closes the panel; the chevrons at its top close it too, and its left edge resizes
 * it, sharing the Ask panel's width, since only one of the two shows at a time.
 *
 * Select whole stack checks each of the stack's reviews an action fits in the list, which it opens
 * when a review shows, for the list's bar to act on them; Rerun stack reruns each review Rerun fits,
 * and says at once what it does, then what it did, which reviews it left alone and why, and why any
 * call failed.
 */
export function StackPanel(props: { store: PageStore; panel: StackPanelState; filters: ListFilters; list: StackList; id: string }) {
  const store = props.store;
  const [windowWidth, setWindowWidth] = createSignal(window.innerWidth);
  const shownWidth = () => fitAskWidth(askWidth.width(), windowWidth());
  const maxWidth = () => fitAskWidth(Number.POSITIVE_INFINITY, windowWidth());
  const members = createMemo(() => membersOf(store, props.list, props.id));
  const first = () => members()[0]?.stack;
  /** The open review's run, which the panel marks. */
  const current = () => {
    const place = store.place();
    return place?.kind === "review" ? place.runId : null;
  };
  const feedback = createFeedback();
  const [acting, setActing] = createSignal<ReadonlySet<string> | null>(null);
  const busy = () => store.held() || feedback.pending();
  let panel: HTMLElement | undefined;

  const buttons = () => [...(panel?.querySelectorAll<HTMLButtonElement>(".stack-member-open") ?? [])];
  const openMember = (member: Member) => {
    if (member.route) store.open(member.route);
    else if (member.url) void store.openUrl(member.url).catch(() => undefined);
  };
  const openOnGitHub = (event: MouseEvent, url: string) => {
    event.preventDefault();
    void store.openUrl(url).catch(() => undefined);
  };

  // Each time the panel opens, the focus goes to the open review's PR, or the stack's first.
  createEffect(
    () => props.panel.focusing(),
    () => {
      requestAnimationFrame(() => (panel?.querySelector<HTMLButtonElement>("[data-current] .stack-member-open") ?? buttons()[0])?.focus());
    },
  );

  onSettled(() => {
    const resized = () => setWindowWidth(window.innerWidth);
    // Capture, so j and k move in the panel before a list or a walkthrough behind it steps.
    const keys = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.metaKey || event.ctrlKey || event.altKey || typing(event)) return;
      if (!(event.target instanceof Node) || !panel?.contains(event.target)) return;
      if (event.key === "Escape") {
        event.preventDefault();
        props.panel.close();
        return;
      }
      if (event.key !== "j" && event.key !== "k") return;
      event.preventDefault();
      const all = buttons();
      if (all.length === 0) return;
      const at = all.indexOf(document.activeElement as HTMLButtonElement);
      const by = event.key === "j" ? 1 : -1;
      const next = all[at < 0 ? (by > 0 ? 0 : all.length - 1) : (at + by + all.length) % all.length];
      next.focus();
      next.scrollIntoView?.({ block: "nearest" });
    };
    window.addEventListener("resize", resized);
    document.addEventListener("keydown", keys, true);
    return () => {
      window.removeEventListener("resize", resized);
      document.removeEventListener("keydown", keys, true);
    };
  });

  const selectable = () => members().filter((member) => member.selectable);
  const rerunnable = () => members().filter((member) => member.rerun);

  function selectWholeStack() {
    const view = props.list === "past" ? props.filters.past : props.filters.reviews;
    view.setChecked(new Set([...view.checked(), ...selectable().map((member) => member.key)]));
    const route = props.list === "past" ? "/past" : "/";
    if (store.state.route !== route) store.open(route);
  }

  async function rerunStack() {
    if (store.heldNow() || feedback.busy()) return;
    const all = untrack(members);
    const fit = all.filter((member) => member.rerun);
    const left = all.filter((member) => !member.rerun);
    const action = ACTIONS.retry;
    setActing(new Set(fit.map((member) => member.key)));
    await feedback.run(action.pending(whatOf(fit), fit.length), async () => {
      let outcomes: Outcome[];
      try {
        outcomes = await store.actOn(action.command, fit.map((member) => member.key), action.flags);
      } finally {
        setActing(null);
      }
      const worked = fit.filter((_, i) => outcomes[i].error === undefined);
      const did = worked.length > 0 ? action.done(whatOf(worked), outcomes.filter((outcome) => outcome.error === undefined)) : "";
      return { text: [did, leftWords("retry", left)].filter(Boolean).join(" "), failed: failedWords(fit, outcomes) };
    });
  }

  const title = () => {
    const stack = first();
    return stack ? `Stack · ${plural(stack.size, "PR")} · ${stack.bottom_base_ref}` : "Stack";
  };

  return (
    <aside
      id="stack-panel"
      class="stack-panel"
      aria-label={title()}
      style={{ "--ask-width": `${shownWidth()}px` }}
      ref={(element: HTMLElement) => (panel = element)}
    >
      <ResizeHandle width={askWidth} shown={shownWidth} max={maxWidth} label="Resize the stack panel" controls="stack-panel" />
      <header class="stack-panel-head">
        <div class="stack-panel-bar">
          <h2 class="stack-panel-title">{title()}</h2>
          <IconButton label="Close the stack panel (Esc)" onClick={() => props.panel.close()}>
            <ChevronsRightIcon />
          </IconButton>
        </div>
        <Show when={members().length > 0}>
          <div class="stack-panel-actions">
            <Button disabled={selectable().length === 0} onClick={selectWholeStack}>
              Select whole stack
            </Button>
            <Button disabled={busy() || rerunnable().length === 0} onClick={() => void rerunStack()}>
              Rerun stack
            </Button>
            <span class="stack-panel-keys">j k move · Enter opens</span>
          </div>
        </Show>
        <FeedbackLine feedback={feedback} held={busy()} />
      </header>
      <div class="stack-panel-body">
        <Show
          when={members().length > 0}
          fallback={<p class="w-hint">{store.state.listed ? "This stack is no longer in the list." : "Reading reviews…"}</p>}
        >
          <ol class="stack-members">
            <For each={members()} keyed={(member) => member.key}>
              {(member) => {
                const isCurrent = () => member().route !== null && member().key === current();
                const meta = () =>
                  [
                    member().author ? `@${member().author}` : null,
                    member().size,
                    member().drafts,
                    acting()?.has(member().key) ? ACTIONS.retry.row : null,
                  ].filter(Boolean);
                return (
                  <li class="stack-member" data-member={member().key} data-current={isCurrent() ? "" : undefined} aria-current={isCurrent() ? "true" : undefined}>
                    <span class="stack-member-place">
                      {member().stack.position} of {member().stack.size}
                    </span>
                    <div class="stack-member-body">
                      <button type="button" class="stack-member-open" onClick={() => openMember(member())}>
                        {member().title}
                      </button>
                      <p class="stack-member-meta">
                        <span class="stack-member-status">
                          <StatusDot status={member().dot} />
                          {member().status}
                        </span>
                        {meta().map((part) => ` · ${part}`).join("")}
                        <Show when={member().url}>
                          {(url) => (
                            <>
                              {" · "}
                              <a class="w-link" href={url()} onClick={(event) => openOnGitHub(event, url())}>
                                {member().ref}
                              </a>
                            </>
                          )}
                        </Show>
                      </p>
                      <Show when={member().reason}>{(reason) => <p class="stack-member-reason">{reason()}</p>}</Show>
                    </div>
                  </li>
                );
              }}
            </For>
          </ol>
        </Show>
      </div>
    </aside>
  );
}
