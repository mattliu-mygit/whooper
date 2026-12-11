/**
 * Whether a key goes into text the user types, where a letter is text rather than a shortcut: an
 * editable element, a text box, or a select. A radio button or a checkbox takes no text, but most
 * shortcuts still stay off while one has the focus; `radio` or `checkbox` lets the shortcuts work on
 * that kind of input, as the decision's Comment and Approve and the list's row checkboxes need.
 */
export function typing(event: KeyboardEvent, keysOn: { radio?: boolean; checkbox?: boolean } = {}): boolean {
  const target = event.target;
  if (!(target instanceof HTMLElement)) return false;
  if (target.isContentEditable || target instanceof HTMLTextAreaElement || target instanceof HTMLSelectElement) return true;
  if (!(target instanceof HTMLInputElement)) return false;
  return !((keysOn.radio && target.type === "radio") || (keysOn.checkbox && target.type === "checkbox"));
}

/**
 * Whether a dialog, an alert dialog, or a menu shows, which takes the keys, Escape among them, for
 * itself; `except` leaves out the elements it matches, as the Ask panel's own Comment box.
 */
export function overlayOpen(except?: string): boolean {
  return [...document.querySelectorAll<HTMLElement>('[role="dialog"], [role="alertdialog"], [role="menu"]:not([hidden])')].some(
    (element) => !(except && element.matches(except)) && (element.checkVisibility?.() ?? true),
  );
}
