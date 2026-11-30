/**
 * Shows the page light or dark, as Prompting Time's `theme` message says: sets data-theme on the root
 * element, which @prompting-time/ui's CSS reads. Before the first message the page follows the
 * system's setting.
 *
 * @prompting-time/ui 0.2.0 exports this as applyTheme, which also turns transitions off while the
 * colors change; 0.1.0 has no applyTheme, and its CSS is dark whatever data-theme says. Once the page
 * depends on 0.2.0, import applyTheme from it and delete this file.
 */
export function applyTheme(mode: "light" | "dark"): void {
  document.documentElement.dataset.theme = mode;
}
