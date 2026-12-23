import type { JSX } from "@solidjs/web";

/** A cloud, which marks a review that ran on a provider, drawn as solid-ditto draws its icons. */
export function CloudIcon() {
  return (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <path d="M18 10h-1.26A8 8 0 1 0 9 20h9a5 5 0 0 0 0-10z" />
    </svg>
  );
}

/** The providers' names as people write them, by the name eevee's config gives each. */
const PROVIDER_NAMES: Record<string, string> = { coreweave: "CoreWeave" };

/** A provider's name as the page shows it: "CoreWeave" for coreweave, else the name eevee's config gives it. */
export function providerName(provider: string): string {
  return PROVIDER_NAMES[provider] ?? provider;
}

/** Where a review ran, for one on a provider: the cloud and its words, such as "CoreWeave", kept
 * together on one line. */
export function PlaceMark(props: { words: string }) {
  return (
    <span class="w-mark">
      <CloudIcon />
      {props.words}
    </span>
  );
}

/**
 * A review's details line, on one line that never wraps: the mark of where it ran, for a review on a
 * provider, then its parts, most important first, each after a " · ". A part that doesn't fit drops out
 * whole, with the " · " before it, so no part is cut mid-word (app.css .w-details).
 */
export function Details(props: { class?: string; mark?: string | null; parts: (JSX.Element | string | null | undefined)[]; title?: string }) {
  const parts = () => [...(props.mark ? [<PlaceMark words={props.mark} />] : []), ...props.parts.filter((part) => part !== null && part !== undefined && part !== "")];
  return (
    <span class={props.class ? `w-details ${props.class}` : "w-details"} title={props.title}>
      {parts().map((part, i) => (
        <span>
          {i > 0 ? <span class="w-sep"> · </span> : null}
          {part}
        </span>
      ))}
    </span>
  );
}
