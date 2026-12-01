import { createSignal, onSettled, Show, untrack } from "solid-js";
import { ChevronDownIcon, ChevronRightIcon } from "@prompting-time/ui";
import type { JSX } from "@solidjs/web";
import type { PageStore } from "../store";
import { Description } from "./Description";

type FoldSectionProps = {
  /** The part's ID, such as "places": the navigator scrolls to it, and the memory keeps its fold by it. */
  part: string;
  runId: string;
  title: JSX.Element;
  /** What the section holds, after its title open or folded, such as "4" or "Checked 3 things · 1 not checked". */
  count?: string;
  /** After the count only while open, such as "j and k step through them". */
  openNote?: string;
  /** After the count only while folded, in one line cut short, such as the first words of a summary. */
  foldedNote?: string;
  open: boolean;
  onToggle(open: boolean): void;
  /** The section's own classes besides walk-section, such as walk-prose for a column of prose. */
  class?: string;
  /** The body's own classes, such as walk-layers for the layers' wider gap. */
  bodyClass?: string;
  children: JSX.Element;
  /** Under the body and outside the fold, shown open or folded, such as a view's summary line. */
  unfolded?: JSX.Element;
};

/**
 * A walkthrough section folded behind its title: the title is a button with an arrow, which a click,
 * Enter, or Space opens and folds without animating, and what the section holds after it. The body
 * stays drawn, hidden while folded and marked data-fold, so the find bar reads it and opens the
 * section with the button that controls it when the current match is inside.
 */
export function FoldSection(props: FoldSectionProps) {
  const titleId = () => `${props.part}-${props.runId}`;
  const bodyId = () => `${props.part}-body-${props.runId}`;
  const note = () => [props.count, props.open ? props.openNote : null].filter(Boolean).join(" · ");
  return (
    <section
      class={["walk-section", props.class].filter(Boolean).join(" ")}
      data-part={props.part}
      data-open={props.open ? "" : undefined}
      aria-labelledby={titleId()}
    >
      <h3>
        <button type="button" class="walk-fold" aria-expanded={props.open ? "true" : "false"} aria-controls={bodyId()} onClick={() => props.onToggle(!props.open)}>
          {props.open ? <ChevronDownIcon /> : <ChevronRightIcon />}
          <span id={titleId()}>{props.title}</span>
          <Show when={note()}>{(text) => <>{" "}<span class="walk-count">{text()}</span></>}</Show>
          <Show when={!props.open && props.foldedNote}>{(text) => <>{" "}<span class="walk-count walk-fold-gist">{text()}</span></>}</Show>
        </button>
      </h3>
      <div class={["walk-section-body", props.bodyClass].filter(Boolean).join(" ")} id={bodyId()} data-fold hidden={!props.open}>
        {props.children}
      </div>
      {props.unfolded}
    </section>
  );
}

/**
 * The PR's description as GitHub draws it, or as Markdown before Whooper saved that, cut to about 8
 * lines; Show all opens the rest and Show less cuts it again. The find bar opens it when the current match is in the cut part.
 */
export function DescriptionText(props: { store: PageStore; text: string; id: string }) {
  const [all, setAll] = createSignal(false);
  // Whether the text runs past the 8 lines, so there is a rest to show.
  const [long, setLong] = createSignal(false);
  let box: HTMLDivElement | undefined;
  const measure = () => {
    if (box && !untrack(all)) setLong(box.scrollHeight > box.clientHeight + 1);
  };
  onSettled(() => {
    const frame = requestAnimationFrame(measure);
    const observer = new ResizeObserver(measure);
    if (box) {
      observer.observe(box);
      if (box.firstElementChild) observer.observe(box.firstElementChild);
    }
    return () => {
      cancelAnimationFrame(frame);
      observer.disconnect();
    };
  });
  return (
    <>
      <div
        class="walk-description pr-description"
        id={props.id}
        ref={(element: HTMLDivElement) => { box = element; }}
        data-clip={all() ? undefined : ""}
        data-long={long() ? "" : undefined}
      >
        <Description store={props.store} text={props.text} />
      </div>
      <Show when={long()}>
        <button
          type="button"
          class="walk-link walk-description-more"
          aria-expanded={all() ? "true" : "false"}
          aria-controls={props.id}
          onClick={() => {
            const showAll = !all();
            setAll(showAll);
            if (!showAll) requestAnimationFrame(measure);
          }}
        >
          {all() ? "Show less" : "Show all"}
        </button>
      </Show>
    </>
  );
}
