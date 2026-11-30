import { afterEach, describe, expect, it } from "vitest";
import { anchorText, readSelection, withQuote } from "./selection";

/** A file of the diff as Pierre draws it, in a shadow root under a [data-path] element, with the given rows in its columns. */
function diffOf(path: string, columns: Record<string, string[]>) {
  const root = document.body.appendChild(document.createElement("div"));
  const file = root.appendChild(document.createElement("div"));
  file.dataset.path = path;
  const shadow = file.appendChild(document.createElement("diffs-container")).attachShadow({ mode: "open" });
  for (const [column, rows] of Object.entries(columns)) {
    const code = shadow.appendChild(document.createElement("code"));
    code.setAttribute(column, "");
    code.innerHTML = rows.join("");
  }
  return { root, shadow };
}

/** Selects the row matching selector, through getComposedRanges as WebKit gives it. */
function selectRow(shadow: ShadowRoot, selector: string) {
  const range = document.createRange();
  range.selectNodeContents(shadow.querySelector(selector)!);
  Object.assign(document.getSelection()!, { getComposedRanges: () => [range] });
}

afterEach(() => {
  document.body.innerHTML = "";
  Reflect.deleteProperty(document.getSelection()!, "getComposedRanges");
  document.getSelection()!.removeAllRanges();
});

describe("where selected text sits", () => {
  it("anchors a removed line on the LEFT and any other line on the RIGHT by its number in the head", () => {
    const { root, shadow } = diffOf("src/a.go", {
      "data-deletions": [
        '<div id="gone" data-line="11" data-line-type="change-deletion">old()</div>',
        '<div id="left-context" data-line="9" data-alt-line="12" data-line-type="context">same()</div>',
      ],
      "data-additions": ['<div id="added" data-line="14" data-line-type="change-addition">new()</div>'],
    });
    selectRow(shadow, "#gone");
    expect(readSelection(root)).toMatchObject({ text: "old()", anchor: { kind: "code", path: "src/a.go", side: "LEFT", line: 11 } });
    selectRow(shadow, "#left-context");
    expect(readSelection(root)?.anchor).toEqual({ kind: "code", path: "src/a.go", side: "RIGHT", line: 12 });
    selectRow(shadow, "#added");
    expect(readSelection(root)?.anchor).toEqual({ kind: "code", path: "src/a.go", side: "RIGHT", line: 14 });
  });

  it("anchors text selected within one draft comment at the comment's line, and text across two by where it sits", () => {
    const root = document.body.appendChild(document.createElement("div"));
    root.innerHTML =
      '<section aria-label="Draft comment on a.go:7" data-draft-path="src/a.go" data-draft-side="LEFT" data-draft-line="7"><p id="one">Drop the retry</p></section>' +
      '<section aria-label="Draft comment on a.go:9" data-draft-path="src/a.go" data-draft-side="RIGHT" data-draft-line="9"><p id="two">Name it</p></section>';
    const range = document.createRange();
    range.selectNodeContents(root.querySelector("#one")!);
    document.getSelection()!.addRange(range);
    expect(readSelection(root)).toMatchObject({ text: "Drop the retry", anchor: { kind: "code", path: "src/a.go", side: "LEFT", line: 7 } });
    range.setEnd(root.querySelector("#two")!.firstChild!, 4);
    expect(readSelection(root)?.anchor).toEqual({ kind: "prose", from: "Draft comment on a.go:7" });
    document.getSelection()!.removeAllRanges();
    root.remove();
  });

  it("anchors prose to its section's heading, without the heading's counts, and nothing outside root", () => {
    const root = document.body.appendChild(document.createElement("div"));
    root.innerHTML = '<section aria-labelledby="h"><h3 id="h">Places to look <span class="walk-count">2 · j and k</span></h3><p id="p">Names fail</p></section>';
    const outside = document.body.appendChild(document.createElement("p"));
    outside.textContent = "elsewhere";
    const range = document.createRange();
    range.selectNodeContents(root.querySelector("#p")!);
    document.getSelection()!.addRange(range);
    expect(readSelection(root)).toMatchObject({ text: "Names fail", anchor: { kind: "prose", from: "Places to look" } });
    document.getSelection()!.removeAllRanges();
    range.selectNodeContents(outside);
    document.getSelection()!.addRange(range);
    expect(readSelection(root)).toBeNull();
  });

  it("says where an anchor sits, and quotes a selection in the review's message", () => {
    expect(anchorText({ kind: "code", path: "src/a.go", side: "LEFT", line: 11 })).toBe("src/a.go:11 (a removed line)");
    expect(anchorText({ kind: "prose", from: "Verdict" })).toBe("Verdict");
    expect(withQuote("Thanks!", "line one\nline two", "Why?")).toBe("Thanks!\n\n> line one\n> line two\n\nWhy?");
    expect(withQuote("", "x", "y")).toBe("> x\n\ny");
  });
});
