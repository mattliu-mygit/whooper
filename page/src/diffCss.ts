/**
 * CSS inside every code diff's Shadow DOM, for Diff's `css` prop, so the diff keeps GitHub's density
 * where the custom properties in app.css can't reach: the row that says how many unchanged lines a
 * gap hides is one code row tall, not Pierre's fixed 32px, so with the 4px gaps above and below it a
 * gap takes 26px, about GitHub's 28px hunk row.
 */
export const COMPACT_DIFF_CSS = "[data-separator=line-info],[data-separator=line-info-basic],[data-separator=metadata]{height:var(--diffs-line-height)}";
