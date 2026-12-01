import { createMemo, createSignal, For, Show } from "solid-js";
import type { Overview } from "../protocol";

type Flow = NonNullable<Overview["flow"]>;
type FlowCall = Flow["calls"][number];

/** Words beside each call, so its color is never the only cue. */
const STATUS_WORDS: Record<FlowCall["status"], string> = { same: "", added: "new", removed: "removed", changed: "changed" };
/**
 * The diagram's text is the code font at 12px, whose every character is about 0.6em wide; this
 * allows a little more, so a label sized by its length always fits the box drawn for it.
 */
export const CHARACTER = 7.6;
/** A lane is as wide as its name needs, between these; a longer name wraps to two lines, then is cut. */
export const LANE_MIN = 112;
export const LANE_MAX = 208;
/** Room between a name and its box's edge, and between a box and the next lane's. */
const PAD = 10;
const GAP = 8;
const LINE = 15;
/** A call's row with a one-line label; each further line of its label adds LINE. */
const ROW = 40;
/** The most a call to itself may widen the diagram right of the last lane for its label. */
const SELF_MAX = 320;

/** Where a name may break: after a dot, slash, colon, underscore, dash, comma, space, or parenthesis, and before a capital that follows a lower-case letter or digit. */
function pieces(name: string): string[] {
  return name.split(/(?<=[./:_\-,\s(])|(?<=[a-z0-9])(?=[A-Z])/).filter(Boolean);
}

/** Text cut to at most max characters, its last one an ellipsis when cut. */
export function cut(text: string, max: number): string {
  if (text.length <= max) return text;
  return max <= 1 ? "…" : `${text.slice(0, max - 1).trimEnd()}…`;
}

/**
 * A name in at most two lines of at most max characters each, broken where pieces() allows, or
 * anywhere when one piece is longer than a line; the second line is cut with an ellipsis when the
 * rest doesn't fit.
 */
export function wrapName(name: string, max: number): { lines: string[]; cut: boolean } {
  if (name.length <= max) return { lines: [name], cut: false };
  let first = "";
  const parts = pieces(name);
  for (const part of parts) {
    if ((first + part).trimEnd().length > max) break;
    first += part;
  }
  // No break fits the first line: break inside the first piece.
  if (first.trim() === "") first = name.slice(0, max);
  const rest = name.slice(first.length).trimStart();
  const second = cut(rest, max);
  return { lines: [first.trimEnd(), second], cut: second !== rest };
}

/** One participant's lane: its name's lines, how wide its lane is, and whether its name was cut. */
interface Lane {
  name: string;
  lines: string[];
  cut: boolean;
  width: number;
  center: number;
}

/**
 * Text in lines of at most max characters, never cut: broken at spaces, and a word longer than a
 * line broken where pieces() allows, or at the line's end when no piece fits.
 */
export function wrapText(text: string, max: number): string[] {
  const width = Math.max(1, Math.floor(max));
  const lines: string[] = [];
  let line = "";
  for (const word of text.trim().split(/ +/)) {
    if (line && line.length + 1 + word.length <= width) {
      line += ` ${word}`;
      continue;
    }
    if (line) lines.push(line);
    let rest = word;
    while (rest.length > width) {
      let head = "";
      for (const part of pieces(rest)) {
        if (head.length + part.length > width) break;
        head += part;
      }
      if (!head) head = rest.slice(0, width);
      lines.push(head);
      rest = rest.slice(head.length);
    }
    line = rest;
  }
  lines.push(line);
  return lines;
}

/** One run of a call's label in one style: the old label, the arrow before the new one, the label, or its status word. */
export interface CallPart {
  kind: "old" | "to" | "label" | "tag";
  text: string;
}

/**
 * A call's label in lines of at most room pixels, never cut: a changed call's old label, struck, on
 * its own lines, then "→ " and the new label on the next; the status word follows the last line, or
 * goes on a line of its own when it doesn't fit there.
 */
export function wrapCall(call: Pick<FlowCall, "label" | "old_label" | "status">, room: number): CallPart[][] {
  const max = Math.max(8, Math.floor(room / CHARACTER));
  const lines: CallPart[][] = [];
  const old = call.status === "changed" && call.old_label ? call.old_label : null;
  if (old) for (const text of wrapText(old, max)) lines.push([{ kind: "old", text }]);
  // A no-break space keeps the arrow on the new label's first line; it is a plain space once drawn.
  wrapText(old ? `→\u00a0${call.label}` : call.label, max).forEach((text, index) => {
    if (old && index === 0) lines.push([{ kind: "to", text: "→ " }, { kind: "label", text: text.slice(2) }]);
    else lines.push([{ kind: "label", text }]);
  });
  const tag = STATUS_WORDS[call.status];
  if (tag) {
    const last = lines[lines.length - 1];
    if (lineLength(last) + 1 + tag.length <= max) last.push({ kind: "tag", text: ` ${tag}` });
    else lines.push([{ kind: "tag", text: tag }]);
  }
  return lines;
}

/** The class each run of a call's label is drawn with. */
const PART_CLASS: Record<CallPart["kind"], string | undefined> = { old: "flow-old", to: undefined, label: "flow-label", tag: "flow-tag" };

/** How many characters a line of a call's label has. */
export function lineLength(line: CallPart[]): number {
  return line.reduce((sum, part) => sum + part.text.length, 0);
}

/** The whole call in words, as its accessible name and the line a click shows under the diagram. */
export function callText(call: FlowCall): string {
  return `${call.from} to ${call.to}: ${call.status === "changed" && call.old_label ? `${call.old_label}, now ` : ""}${call.label}${STATUS_WORDS[call.status] ? `, ${STATUS_WORDS[call.status]}` : ""}`;
}

/**
 * The calls one input makes before and after the change, overlaid on one set of lifelines: a call
 * only the old code makes is struck through in red and stays drawn, a new one is green, and a
 * changed one shows its old label struck before its new one.
 *
 * Each lane is as wide as its name needs, up to LANE_MAX; a longer name wraps to two lines in its
 * box, breaking at a dot or between camelCase words, and is cut with an ellipsis past that. A call's
 * label is never cut: one too long for its arrow wraps, on a halo over the lifelines it crosses, from
 * the arrow's left end to the diagram's right edge, and its row grows to hold every line. A changed
 * call's old label and new one take lines of their own. A click, or Enter, on a call or a cut name
 * writes it whole on the line under the diagram, and a call with lines also opens them in the
 * walkthrough's code. When the lanes are wider
 * than the column, the diagram scrolls sideways in its own box, names and lifelines together.
 */
export function FlowDiagram(props: { flow: Flow; onOpen(path: string, line: number, text: string): void }) {
  const [shown, setShown] = createSignal<{ key: string; text: string } | null>(null);
  const lanes = createMemo((): Lane[] => {
    const names = [...new Set(props.flow.calls.flatMap((call) => [call.from, call.to]))];
    const perLine = Math.floor((LANE_MAX - GAP - 2 * PAD) / CHARACTER);
    let left = 0;
    return names.map((name) => {
      const wrapped = wrapName(name, perLine);
      const longest = Math.max(...wrapped.lines.map((line) => line.length));
      const width = Math.min(LANE_MAX, Math.max(LANE_MIN, Math.ceil(longest * CHARACTER) + 2 * PAD + GAP));
      const lane = { name, ...wrapped, width, center: left + width / 2 };
      left += width;
      return lane;
    });
  });
  const lane = (name: string) => lanes().find((entry) => entry.name === name)!;
  const lanesWidth = () => lanes().reduce((sum, entry) => sum + entry.width, 0);
  const headerLines = () => Math.max(1, ...lanes().map((entry) => entry.lines.length));
  const boxHeight = () => headerLines() * LINE + 12;
  const top = () => 6 + boxHeight() + 18;
  /** How far right a call to itself writes its label: past the lane's arrow. */
  const selfStart = (call: FlowCall) => lane(call.from).center + 32;
  /** How wide a call to itself would like the diagram, for its longest line unbroken. */
  const selfNeed = (call: FlowCall) => selfStart(call) + (Math.max(...wrapCall(call, Infinity).map(lineLength)) + 1) * CHARACTER;
  const width = () => {
    const selves = props.flow.calls.filter((call) => call.from === call.to);
    const need = Math.max(lanesWidth(), ...selves.map(selfNeed));
    return Math.ceil(Math.min(need, lanesWidth() + SELF_MAX));
  };
  /**
   * Each call's row: its label's lines, where they start, and where the row and its arrow are. A
   * label whose lines fit over its arrow unbroken is centered on it; a longer one starts at the arrow's
   * left end and wraps in the room from there to the diagram's right edge, and its row grows a LINE
   * for each line past the first, its arrow staying under the last.
   */
  const rows = createMemo(() => {
    let next = top();
    return props.flow.calls.map((call) => {
      const self = call.from === call.to;
      const from = lane(call.from).center;
      const to = lane(call.to).center;
      const left = Math.min(from, to);
      const span = Math.abs(to - from) - 2 * PAD;
      const whole = wrapCall(call, Infinity);
      const centered = !self && whole.every((line) => lineLength(line) * CHARACTER <= span);
      const start = self ? selfStart(call) : left + PAD;
      const lines = centered ? whole : wrapCall(call, Math.max(span, width() - 4 - start));
      const longest = Math.max(...lines.map(lineLength)) * CHARACTER;
      const row = { call, self, from, to, lines, centered, x: centered ? (from + to) / 2 : start, longest, top: next, height: ROW + (lines.length - 1) * LINE };
      next += row.height;
      return row;
    });
  });
  const height = () => {
    const last = rows()[rows().length - 1];
    return (last ? last.top + last.height : top()) + 12;
  };
  const show = (key: string, text: string) => setShown((now) => (now?.key === key ? null : { key, text }));
  const keys = (act: () => void) => (event: KeyboardEvent) => {
    if (event.key === "Escape" && shown()) {
      event.preventDefault();
      setShown(null);
      return;
    }
    if (event.key !== "Enter" && event.key !== " ") return;
    event.preventDefault();
    act();
  };
  return (
    <div class="flow">
      <p class="flow-input"><span class="flow-input-label">Input</span> <code>{props.flow.input}</code></p>
      <div class="flow-canvas">
        <svg class="flow-diagram" viewBox={`0 0 ${width()} ${height()}`} width={width()} height={height()} role="group" aria-label={`${props.flow.title}: calls before and after this change`}>
          <defs>
            <marker id="flow-arrow" viewBox="0 0 8 8" refX="7" refY="4" markerWidth="7" markerHeight="7" orient="auto-start-reverse"><path d="M0,0 L8,4 L0,8 z" fill="context-stroke" /></marker>
          </defs>
          <For each={lanes()}>
            {(actor) => {
              const key = () => `actor:${actor.name}`;
              const open = () => show(key(), `Participant: ${actor.name}`);
              return (
                <g
                  class="flow-actor"
                  data-cut={actor.cut ? "" : undefined}
                  data-shown={shown()?.key === key() ? "" : undefined}
                  aria-hidden={actor.cut ? undefined : "true"}
                  role={actor.cut ? "button" : undefined}
                  tabindex={actor.cut ? 0 : undefined}
                  aria-label={actor.cut ? `Participant: ${actor.name}` : undefined}
                  onClick={() => actor.cut && open()}
                  onKeyDown={keys(open)}
                >
                  <line x1={actor.center} y1={6 + boxHeight()} x2={actor.center} y2={height() - 4} />
                  <rect x={actor.center - actor.width / 2 + GAP / 2} y={6} width={actor.width - GAP} height={boxHeight()} rx={3} />
                  <text x={actor.center} y={6 + 6 + LINE - 4 + (headerLines() - actor.lines.length) * (LINE / 2)} text-anchor="middle" aria-hidden="true">
                    <For each={actor.lines}>{(line, index) => <tspan x={actor.center} dy={index() === 0 ? 0 : LINE}>{line}</tspan>}</For>
                  </text>
                </g>
              );
            }}
          </For>
          <For each={rows()}>
            {(row, index) => {
              const call = row.call;
              /** The arrow: under the label's last line, or, for a call to itself, beside its first. */
              const y = () => row.top + 16 + (row.self ? 0 : (row.lines.length - 1) * LINE);
              const key = () => `call:${index()}`;
              const text = () => `${callText(call)}${call.path ? ` (${call.path}:${call.line})` : ""}`;
              const open = () => {
                show(key(), text());
                if (call.path && call.line) props.onOpen(call.path, call.line, callText(call));
              };
              const hitLeft = () => Math.min(row.from, row.to) - 6;
              const hitRight = () => Math.max(row.from, row.to, row.centered ? row.x + row.longest / 2 : row.x + row.longest) + 6;
              return (
                <g
                  class="flow-call"
                  data-status={call.status}
                  data-lines={row.lines.length}
                  data-shown={shown()?.key === key() ? "" : undefined}
                  role="button"
                  tabindex={0}
                  aria-label={callText(call)}
                  onClick={open}
                  onKeyDown={keys(open)}
                >
                  <rect class="flow-hit" x={hitLeft()} y={row.top - 8} width={Math.min(width(), hitRight()) - hitLeft()} height={row.height - 4} />
                  <Show
                    when={!row.self}
                    fallback={<path d={`M${row.from},${y() - 6} h26 v12 h-23`} fill="none" marker-end="url(#flow-arrow)" />}
                  >
                    <line x1={row.from} y1={y()} x2={row.to + (row.to > row.from ? -3 : 3)} y2={y()} marker-end="url(#flow-arrow)" />
                  </Show>
                  <text x={row.x} y={row.self ? y() + 4 : row.top + 8} text-anchor={row.centered ? "middle" : "start"}>
                    <For each={row.lines}>
                      {(line, at) => (
                        <tspan class="flow-line" x={row.x} dy={at() === 0 ? 0 : LINE}>
                          <For each={line}>{(part) => <tspan class={PART_CLASS[part.kind]}>{part.text}</tspan>}</For>
                        </tspan>
                      )}
                    </For>
                  </text>
                </g>
              );
            }}
          </For>
        </svg>
      </div>
      <p class="flow-shown" aria-live="polite" data-empty={shown() ? undefined : ""}>
        {shown()?.text ?? "Click a call, or a name cut with …, to read it whole here."}
      </p>
      <p class="flow-legend">
        <span><i data-status="same" />before and after</span>
        <span><i data-status="added" />new</span>
        <span><i data-status="changed" />changed: <s>was</s> → now</span>
        <span><i data-status="removed" />removed: struck, not hidden</span>
      </p>
    </div>
  );
}
