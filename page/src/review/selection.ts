/** Where selected text sits: a line of the diff, which a draft comment can go on, or a part of the
 * review's prose, by its name. */
export type Anchor = { kind: "code"; path: string; side: "LEFT" | "RIGHT"; line: number } | { kind: "prose"; from: string };

/** A box on screen, as getBoundingClientRect gives it. */
export interface Rect {
  top: number;
  bottom: number;
  left: number;
  right: number;
}

/** Text the user selected in the review, where it sits, the box it fills on screen, and the element
 * outside any shadow root that holds it, such as a diff's diffs-container, which moves with the
 * selection as the review scrolls and outlives Pierre drawing the lines again. */
export interface Selected {
  text: string;
  anchor: Anchor;
  rect: Rect;
  holder: Element;
}

/** Where an anchor sits, as the Ask panel and the ask's prompt say it: "orders.go:88", "orders.go:88
 * (a removed line)", or the part's name, such as "Description". */
export function anchorText(anchor: Anchor): string {
  if (anchor.kind === "prose") return anchor.from;
  return `${anchor.path}:${anchor.line}${anchor.side === "LEFT" ? " (a removed line)" : ""}`;
}

/** A node's parent, out of a shadow root into its host, as the diff's lines sit in Pierre's shadow DOM. */
const parentOf = (node: Node): Node | null => node.parentNode instanceof ShadowRoot ? node.parentNode.host : node.parentNode;

function closest(node: Node | null, test: (element: Element) => boolean): Element | null {
  for (let at = node; at; at = parentOf(at)) if (at instanceof Element && test(at)) return at;
  return null;
}

/** The line of the diff node sits in, as GitHub counts it: a removed line on the LEFT, any other on the
 * RIGHT by its number in the head. Pierre gives each line its own number as data-line, and a context
 * line in the split view's left column the head's as data-alt-line. */
export function lineOf(node: Node): { path: string; side: "LEFT" | "RIGHT"; line: number } | null {
  const row = closest(node, (element) => element.hasAttribute("data-line") && element.hasAttribute("data-line-type"));
  const path = closest(row, (element) => element.hasAttribute("data-path"))?.getAttribute("data-path");
  if (!row || !path) return null;
  const number = Number(row.getAttribute("data-line"));
  if (row.getAttribute("data-line-type") === "change-deletion") return { path, side: "LEFT", line: number };
  const alt = row.getAttribute("data-alt-line");
  const left = closest(row, (element) => element.hasAttribute("data-deletions")) !== null;
  return { path, side: "RIGHT", line: left && alt ? Number(alt) : number };
}

/** The line of the draft comment card node sits in, which the card's data-draft-* attributes name, so
 * text selected in a comment is asked about at the comment's line. */
function draftOf(node: Node): { card: Element; path: string; side: "LEFT" | "RIGHT"; line: number } | null {
  const card = closest(node, (element) => element.hasAttribute("data-draft-line"));
  if (!card) return null;
  const side = card.getAttribute("data-draft-side") === "LEFT" ? "LEFT" : "RIGHT";
  return { card, path: card.getAttribute("data-draft-path") ?? "", side, line: Number(card.getAttribute("data-draft-line")) };
}

/** The name of the part of the review node sits in: its nearest labelled section, such as
 * "Description", "Layer 2: The handler", or "Draft comment on orders.go:88", or else "the review". */
function partOf(node: Node): string {
  const part = closest(node, (element) => element.matches("section[aria-labelledby], section[aria-label], article[aria-label]"));
  if (!part) return "the review";
  const heading = part.getAttribute("aria-labelledby") ? part.ownerDocument.getElementById(part.getAttribute("aria-labelledby")!) : null;
  if (!heading) return part.getAttribute("aria-label") ?? "the review";
  // A heading's counts, such as "3 · each is a numbered mark", are not its name.
  const name = heading.cloneNode(true) as Element;
  name.querySelectorAll(".walk-count").forEach((count) => count.remove());
  return name.textContent?.trim() || "the review";
}

type Composed = Selection & { getComposedRanges?: (...args: unknown[]) => StaticRange[] };

/** The selected range, reaching into the diff's shadow roots: with getComposedRanges where the browser
 * has it (WebKit, which Prompting Time runs in, and recent Chromium), else the shadow root's own
 * getSelection (older Chromium), else the document's selection. */
function selectedRange(root: HTMLElement): AbstractRange | null {
  const selection = document.getSelection() as Composed | null;
  if (!selection) return null;
  const shadows = [...root.querySelectorAll("diffs-container")].flatMap((host) => (host.shadowRoot ? [host.shadowRoot] : []));
  if (selection.getComposedRanges && shadows.length > 0) {
    let ranges: StaticRange[] = [];
    try {
      ranges = selection.getComposedRanges({ shadowRoots: shadows });
    } catch {
      // Safari 17 takes the shadow roots as arguments rather than in an object.
      ranges = selection.getComposedRanges(...shadows);
    }
    if (ranges[0] && !ranges[0].collapsed) return ranges[0];
  }
  for (const shadow of shadows) {
    const inner = (shadow as ShadowRoot & { getSelection?: () => Selection | null }).getSelection?.();
    if (inner && inner.rangeCount > 0 && !inner.isCollapsed) return inner.getRangeAt(0);
  }
  return selection.rangeCount > 0 && !selection.isCollapsed ? selection.getRangeAt(0) : null;
}

/** A live Range over a static one, which can give its text and box; null when its ends sit in different
 * trees, such as one in a shadow root, which a Range cannot span. */
function liveRange(range: AbstractRange): Range | null {
  if (range instanceof Range) return range;
  try {
    const live = document.createRange();
    live.setStart(range.startContainer, range.startOffset);
    live.setEnd(range.endContainer, range.endOffset);
    return live.collapsed ? null : live;
  } catch {
    return null;
  }
}

/** What the user selected inside root, or null for nothing, or a selection outside root, such as in
 * the Ask panel itself. A selection within one draft comment anchors at the comment's line; one that
 * ends on a line of the diff anchors there, or else where it starts; any other anchors to its part's
 * name. */
export function readSelection(root: HTMLElement): Selected | null {
  const range = selectedRange(root);
  if (!range) return null;
  const inside = (node: Node) => closest(node, (element) => element === root) !== null;
  if (!inside(range.startContainer) || !inside(range.endContainer)) return null;
  const live = liveRange(range);
  const text = (live?.toString() || document.getSelection()?.toString() || "").trim();
  if (!text) return null;
  // Text selected within one draft comment anchors at the comment's line, wherever Pierre draws the card.
  const start = draftOf(range.startContainer);
  const draft = start && start.card === draftOf(range.endContainer)?.card ? { path: start.path, side: start.side, line: start.line } : null;
  const line = draft ?? lineOf(range.endContainer) ?? lineOf(range.startContainer);
  const anchor: Anchor = line ? { kind: "code", ...line } : { kind: "prose", from: partOf(range.startContainer) };
  const box = (live ?? document.getSelection()?.getRangeAt(0))?.getBoundingClientRect?.();
  const rect = box && box.width + box.height > 0 ? box : root.getBoundingClientRect();
  const holder = closest(range.startContainer, (element) => element.getRootNode() === document) ?? root;
  return { text, anchor, rect: { top: rect.top, bottom: rect.bottom, left: rect.left, right: rect.right }, holder };
}

/** A review message with quote and the user's words added: the quote as a Markdown block quote, then
 * the words, after whatever the message said already. */
export function withQuote(message: string, quote: string, words: string): string {
  const quoted = quote
    .trim()
    .split("\n")
    .map((line) => `> ${line}`.trimEnd())
    .join("\n");
  return [message.trim(), `${quoted}\n\n${words.trim()}`].filter(Boolean).join("\n\n");
}
