import { For, Show } from "solid-js";
import type { JSX } from "@solidjs/web";
import type { Explainer, Overview } from "../protocol";
import type { PageStore } from "../store";
import { GlossaryProvider, Inline, TITLE } from "../text";
import { AgentJob } from "./AgentJob";

/** No glossary inside About this PR, whose terms its own list defines just below them. */
const NO_TERMS = () => [];

type CodeRef = NonNullable<Explainer["code"]>[number];
type Decision = NonNullable<Explainer["decisions"]>[number];

/** What About this PR shows, from whichever fields the review wrote: each part, or none. */
export interface About {
  point?: string;
  why?: string;
  what?: string;
  /** Before this PR … Now …, as one paragraph, when the review wrote both. */
  beforeNow?: string;
  /** An older review's rows of what each caller saw before and after. */
  rows: NonNullable<Overview["before_after"]>;
  how?: string;
  code: CodeRef[];
  decisions: Decision[];
  fits?: string;
  glossary: NonNullable<Explainer["glossary"]>;
}

/**
 * About this PR from the overview's explainer, with an older review's parts mapped in where the
 * explainer lacks them, so nothing it wrote is dropped. A review from before the explainer wrote its
 * summary on what the PR is for, which shows as the point; one whose explainer predates point wrote
 * its summary on how the change is built, which shows as How it works with its code_line. Before
 * and now come from the explainer, or else from the overview's top level.
 */
export function aboutOf(overview: Overview): About {
  const e = overview.explainer;
  const oldHow = [e ? overview.summary : undefined, overview.code_line].filter(Boolean).join(" ");
  const pair = e?.before && e.now ? [e.before, e.now] : overview.before && overview.now ? [overview.before, overview.now] : null;
  return {
    point: e?.point ?? (e ? undefined : overview.summary || undefined),
    why: e?.why,
    what: e?.what,
    beforeNow: pair ? pair.join(" ") : undefined,
    rows: overview.before_after ?? [],
    how: e?.how ?? (oldHow || undefined),
    code: e?.code ?? [],
    decisions: e?.decisions ?? [],
    fits: e?.how_it_fits,
    glossary: e?.glossary ?? [],
  };
}

/** Whether About this PR has anything to show. */
export const aboutShows = (about: About) => Boolean(about.point || about.what || about.how || about.beforeNow || about.rows.length > 0);

/** The words a folded About this PR shows after its title. */
export const aboutGist = (about: About) => about.point ?? about.what ?? null;

/** Whether the review lacks the parts a review writes today, so Explain this PR is offered: an
 * explainer without a point, or none. */
export const aboutIsOld = (overview: Overview) => !overview.explainer?.point;

/** One part of About this PR under its small heading. */
function Part(props: { name: string; label: string; children: JSX.Element }) {
  return (
    <div class="walk-about-part" data-about={props.name}>
      <h4 class="walk-eyebrow">{props.label}</h4>
      {props.children}
    </div>
  );
}

/**
 * About this PR, which opens the walkthrough: the point of the PR, why anyone needs it, what it
 * does with Before this PR … Now …, how the code does it with links to its key code, the design
 * decisions it made with the alternative each passed over and the tradeoff, where it fits, and its
 * terms, each with a one-line definition. Elsewhere in the walkthrough, the first use of each term in
 * a paragraph shows its definition when clicked (Inline). `extra` goes under What it does, such as
 * the example inputs' line.
 */
export function AboutBody(props: {
  about: About;
  /** Where a link to code goes: the line on GitHub at the reviewed head, or null for none. */
  codeHref(path: string, line: number): string | null;
  /** A click on a link to code: shows its line in the walkthrough, or else opens it on GitHub. */
  onCode(path: string, line: number): void;
  extra?: JSX.Element;
}) {
  const CodeLink = (link: { path: string; line: number; children: JSX.Element }) => (
    <a
      class="w-link walk-code-link"
      href={props.codeHref(link.path, link.line) ?? undefined}
      title={`${link.path}:${link.line}`}
      onClick={(event) => {
        event.preventDefault();
        props.onCode(link.path, link.line);
      }}
    >
      {link.children}
    </a>
  );
  return (
    <GlossaryProvider value={NO_TERMS}>
      <Show when={props.about.point}>{(point) => <p class="walk-about-point"><Inline text={point()} /></p>}</Show>
      <Show when={props.about.why}>
        {(why) => (
          <Part name="why" label="Why">
            <p><Inline text={why()} /></p>
          </Part>
        )}
      </Show>
      <Show when={props.about.what || props.about.beforeNow || props.about.rows.length > 0 || props.extra}>
        <Part name="what" label="What it does">
          <Show when={props.about.what}>{(what) => <p><Inline text={what()} /></p>}</Show>
          <Show when={props.about.beforeNow}>{(text) => <p><Inline text={text()} /></p>}</Show>
          <Show when={props.about.rows.length > 0}>
            <div class="walk-table-box">
              <table class="walk-before-after">
                <thead><tr><th scope="col"><span class="pt-visually-hidden">What</span></th><th scope="col">Before</th><th scope="col">After</th></tr></thead>
                <tbody>
                  <For each={props.about.rows}>
                    {(row) => <tr><th scope="row">{row.label}</th><td><Inline text={row.before} /></td><td><Inline text={row.after} /></td></tr>}
                  </For>
                </tbody>
              </table>
            </div>
          </Show>
          {props.extra}
        </Part>
      </Show>
      <Show when={props.about.how}>
        {(how) => (
          <Part name="how" label="How it works">
            <p><Inline text={how()} /></p>
            <Show when={props.about.code.length > 0}>
              <ul class="walk-code-links" aria-label="Key code">
                <For each={props.about.code}>
                  {(link) => <li><CodeLink path={link.path} line={link.line}><code class="walk-code">{link.name}</code></CodeLink></li>}
                </For>
              </ul>
            </Show>
          </Part>
        )}
      </Show>
      <Show when={props.about.decisions.length > 0}>
        <Part name="decisions" label="Design decisions">
          <ol class="walk-decisions">
            <For each={props.about.decisions}>
              {(decision) => (
                <li>
                  <p class="walk-decision-choice"><Inline text={decision.choice} /></p>
                  <p><span class="walk-eyebrow">Rather than</span> <Inline text={decision.alternative} /></p>
                  <p>
                    <Inline text={decision.tradeoff} />
                    <Show when={decision.inferred}>{" "}<span class="walk-count">Inferred from the code: the PR doesn't say why.</span></Show>
                    <Show when={decision.path && decision.line ? { path: decision.path, line: decision.line } : null}>
                      {(at) => <>{" "}<CodeLink path={at().path} line={at().line}>Code</CodeLink></>}
                    </Show>
                  </p>
                </li>
              )}
            </For>
          </ol>
        </Part>
      </Show>
      <Show when={props.about.fits}>
        {(fits) => (
          <Part name="fits" label="Where it fits">
            <p><Inline text={fits()} /></p>
          </Part>
        )}
      </Show>
      <Show when={props.about.glossary.length > 0}>
        <Part name="terms" label="Terms">
          <dl class="walk-glossary" aria-label="Terms">
            <For each={props.about.glossary}>
              {(entry) => (
                <div>
                  <dt>{entry.term}</dt>
                  <dd><Inline text={entry.definition} /></dd>
                </div>
              )}
            </For>
          </dl>
        </Part>
      </Show>
    </GlossaryProvider>
  );
}

/**
 * Explain this PR, in About this PR of a review whose overview lacks the point, how, and design
 * decisions a review writes today, such as one from before reviews wrote them: runs whooper explain,
 * which reads the review's record and the PR's head with the agent that rewrites places, in about a
 * minute. While it runs, the line says so with the agent's last steps and Stop; once it ends, the
 * section shows the new explainer as the review is read again, or the line says why it failed or
 * stopped.
 */
export function ExplainRun(props: { store: PageStore; missing: boolean }) {
  const record = () => props.store.state.review?.explain ?? null;
  return (
    <AgentJob
      class="explain-run"
      record={record()}
      working="explaining"
      offer={props.missing}
      startLabel="Explain this PR"
      workingText="Explaining this PR in plain words…"
      queuedText="Waiting to explain this PR…"
      failedText="Couldn't explain the PR"
      stoppedText="Stopped. The walkthrough is as it was."
      interruptedText="The explanation ended before it finished. The walkthrough is as it was."
      tag="whooper-explain"
      start={props.store.explain}
      stop={props.store.stopExplain}
    />
  );
}

/** What About this PR says of a review with nothing to show, above Explain this PR. */
export const NO_EXPLAINER = `${TITLE}'s review didn't explain this PR in plain words.`;
