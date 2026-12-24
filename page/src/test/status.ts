import { waitFor, within } from "@testing-library/dom";

// solid-ditto's FeedbackLine keeps its status on the page from the start, empty until a call gives it
// words, so a screen reader hears what the call did (0.16.3). A page shows several such lines at once,
// so a test finds the status that says something, not the first status there is.

/** The status in `scope` that says something, or null when none does. Throws when more than one does. */
export function queryStatus(scope: HTMLElement = document.body): HTMLElement | null {
  const saying = within(scope)
    .queryAllByRole("status")
    .filter((status) => status.textContent?.trim());
  if (saying.length > 1) throw new Error(`${saying.length} statuses say something: ${saying.map((s) => `"${s.textContent}"`).join(", ")}`);
  return saying[0] ?? null;
}

/** The status in `scope` that says something. Throws when none or more than one does. */
export function getStatus(scope: HTMLElement = document.body): HTMLElement {
  const status = queryStatus(scope);
  if (!status) throw new Error("No status says anything.");
  return status;
}

/** Waits for the status in `scope` that says something. */
export const findStatus = (scope: HTMLElement = document.body, options?: { timeout: number }) => waitFor(() => getStatus(scope), options);
