import { afterEach, describe, expect, it } from "vitest";
import { overlayOpen, typing } from "./keys";

afterEach(() => document.body.replaceChildren());

/** A keydown on a new element made from html. */
function keyOn(html: string): KeyboardEvent {
  document.body.innerHTML = html;
  const event = new KeyboardEvent("keydown", { key: "j" });
  Object.defineProperty(event, "target", { value: document.body.firstElementChild });
  return event;
}

describe("typing", () => {
  // jsdom has no isContentEditable, so an editable element isn't checked here.
  it("counts text boxes, selects, and every other input as typing, and buttons and links as not", () => {
    for (const html of ["<textarea></textarea>", "<select></select>", "<input>", '<input type="search">', '<input type="radio">', '<input type="checkbox">'])
      expect(typing(keyOn(html)), html).toBe(true);
    for (const html of ["<button></button>", '<a href="#x">x</a>', "<div></div>"]) expect(typing(keyOn(html)), html).toBe(false);
  });

  it("lets the shortcuts work on a radio button or a checkbox only when asked to", () => {
    expect(typing(keyOn('<input type="radio">'), { radio: true })).toBe(false);
    expect(typing(keyOn('<input type="checkbox">'), { radio: true })).toBe(true);
    expect(typing(keyOn('<input type="checkbox">'), { checkbox: true })).toBe(false);
    expect(typing(keyOn('<input type="radio">'), { checkbox: true })).toBe(true);
    expect(typing(keyOn("<input>"), { radio: true, checkbox: true })).toBe(true);
  });
});

describe("overlayOpen", () => {
  it("finds any dialog, alert dialog, or menu that isn't hidden, past the elements except matches", () => {
    document.body.innerHTML = '<div role="menu" hidden></div>';
    expect(overlayOpen()).toBe(false);
    document.body.innerHTML = '<div role="menu" hidden></div><div role="alertdialog"></div>';
    expect(overlayOpen()).toBe(true);
    document.body.innerHTML = '<div role="menu"></div>';
    expect(overlayOpen()).toBe(true);
    document.body.innerHTML = '<div role="dialog" class="ask-comment"></div>';
    expect(overlayOpen()).toBe(true);
    expect(overlayOpen(".ask-comment")).toBe(false);
    document.body.innerHTML = '<div role="dialog" class="ask-comment"></div><div role="dialog"></div>';
    expect(overlayOpen(".ask-comment")).toBe(true);
  });

  it("leaves out one the browser says is not visible", () => {
    document.body.innerHTML = '<div role="dialog"></div>';
    Object.defineProperty(document.body.firstElementChild!, "checkVisibility", { value: () => false });
    expect(overlayOpen()).toBe(false);
  });
});
