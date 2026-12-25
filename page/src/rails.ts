import { createContext } from "solid-js";

/**
 * Where a review's side columns put their rails in a narrow page: in the page's own rail, under the
 * tabs' "»", rather than each in a rail of its own beside the review, so three vertical strips don't
 * take a quarter of Prompting Time's plugin pane. Each is undefined while the page is wide or its
 * tabs show, and the walkthrough's navigator and the Ask panel keep their rails beside the review.
 */
export interface RailSlots {
  /** For the walkthrough navigator's rail, while the walkthrough shows. */
  walk(): HTMLElement | undefined;
  /** For the Ask panel's rail. */
  ask(): HTMLElement | undefined;
}

export const RailSlots = createContext<RailSlots>({ walk: () => undefined, ask: () => undefined });
