import { createEffect, createMemo, createSignal, For, onCleanup, onSettled, Show, untrack } from "solid-js";
import { Button } from "solid-ditto";
import { createFeedback, FeedbackLine } from "../feedback";
import type { Capture, CaptureFrame, CaptureSide } from "../protocol";
import type { PageStore } from "../store";
import { plural } from "../text";
import { listenToViewKeys, ViewHead } from "./FullView";
import { viewName } from "./views";

/** How long the player shows each side before it switches to the other while it plays. */
export const SIDE_MS = 1_200;

type Side = "base" | "head";
const SIDE_NAME: Record<Side, string> = { base: "Before", head: "After" };

/** The newest capture, which the walkthrough's line speaks of. */
const newest = (captures: readonly Capture[]) => captures[captures.length - 1] ?? null;
/** The captures that have frames to play, newest last. */
export const playable = (captures: readonly Capture[]) => captures.filter((c) => c.status === "captured" && c.frames.length > 0);

/**
 * The change, played, in one line under About this PR: Capture the change, which starts an agent that
 * runs the change at the merge base and at the head; while it runs, that it does; then the capture's
 * summary with Play the change, which shows its frames in the walkthrough's place, or why it showed
 * nothing, with Capture again.
 */
export function CaptureLine(props: { store: PageStore; captures: readonly Capture[]; canStart: boolean; onOpen(button: HTMLButtonElement): void }) {
  const feedback = createFeedback();
  const last = () => newest(props.captures);
  const start = () =>
    void feedback.run("Starting a capture agent…", async () => {
      const started = await props.store.startCapture();
      // The panel lists the conversation as "Change capture" (OWN_AGENTS in Ask.tsx), not by its number.
      return { text: `Started a capture agent; follow it as Change capture in the Ask panel.` };
    });
  const again = (label: string) => (
    <Show when={props.canStart}>
      <Button disabled={feedback.pending()} onClick={start}>
        {label}
      </Button>
    </Show>
  );
  return (
    <div class="walk-view-line" role="group" aria-label={viewName("capture")}>
      <p>
        <span class="walk-view-name">{viewName("capture")}</span>
        <Show when={last()} fallback="An agent can run the change at the merge base and at the head and show both, with red boxes on what differs.">
          {(capture) => (
            <>
              {capture().status === "capturing" && "An agent is running the change at the merge base and at the head…"}
              {capture().status === "captured" && `${capture().summary ?? ""} `}
              {capture().status === "captured" && <span class="walk-muted">{plural(capture().frames.length, "frame")}.</span>}
              {capture().status === "not_showable" && `Nothing to show: ${capture().summary ?? "running the code shows nothing the change does."}`}
              {capture().status === "failed" && `The capture failed: ${capture().problem ?? "the agent stopped."}`}
            </>
          )}
        </Show>
      </p>
      <Show when={playable(props.captures).length > 0}>
        <Button onClick={(event) => props.onOpen(event.currentTarget)}>Play the change</Button>
      </Show>
      <Show when={last()?.status !== "capturing"}>{again(last() ? "Capture again" : "Capture the change")}</Show>
      <FeedbackLine feedback={feedback} held={false} />
    </div>
  );
}

/** Groups the changed lines, counted from 0, into runs of consecutive lines, each one red box. */
export function lineRuns(changed: readonly number[]): { first: number; last: number }[] {
  const runs: { first: number; last: number }[] = [];
  for (const line of [...changed].sort((a, b) => a - b)) {
    const run = runs[runs.length - 1];
    if (run && line === run.last + 1) run.last = line;
    else runs.push({ first: line, last: line });
  }
  return runs;
}

/** A text side, its changed lines inside red boxes. */
function TextSide(props: { text: string; changed: readonly number[]; boxes: boolean }) {
  const lines = createMemo(() => props.text.replace(/\n$/, "").split("\n"));
  // The side's lines in pieces: each run of changed lines one boxed piece, the lines between plain.
  const pieces = createMemo(() => {
    const out: { lines: string[]; changed: boolean }[] = [];
    let at = 0;
    for (const run of props.boxes ? lineRuns(props.changed) : []) {
      if (run.first > at) out.push({ lines: lines().slice(at, run.first), changed: false });
      out.push({ lines: lines().slice(run.first, run.last + 1), changed: true });
      at = run.last + 1;
    }
    if (at < lines().length) out.push({ lines: lines().slice(at), changed: false });
    return out;
  });
  return (
    <pre class="capture-text">
      <For each={pieces()} keyed={false}>
        {(piece) => (
          <div class={piece().changed ? "capture-box capture-lines" : "capture-lines"} data-changed={piece().changed ? "true" : undefined}>
            {piece().lines.join("\n")}
          </div>
        )}
      </For>
    </pre>
  );
}

/** A screenshot side, with its red boxes drawn over it at the screenshot's scale. */
function ImageSide(props: { url: string; frame: CaptureFrame; side: Side; boxes: boolean }) {
  const size = () => (props.side === "base" ? props.frame.base_size : props.frame.head_size) ?? null;
  const pct = (part: number, whole: number) => `${(part / whole) * 100}%`;
  return (
    <div class="capture-stage">
      <img class="capture-image" src={props.url} alt={`${props.frame.title}, ${SIDE_NAME[props.side].toLowerCase()}`} />
      <Show when={props.boxes && size()}>
        {(s) => (
          <For each={props.frame.boxes ?? []}>
            {(box) => (
              <div
                class="capture-box capture-region"
                data-box={`${box.x},${box.y},${box.width},${box.height}`}
                style={{ left: pct(box.x, s().width), top: pct(box.y, s().height), width: pct(box.width, s().width), height: pct(box.height, s().height) }}
              />
            )}
          </For>
        )}
      </Show>
    </div>
  );
}

/**
 * The change, played, in full in the walkthrough's place: the newest capture's frames, each the same
 * scenario at the merge base and at the head. The player switches between Before and After every
 * SIDE_MS while it plays, like a short video of the change, with red boxes on what differs; Pause
 * holds a side, Before and After show one, and j and k step through the frames.
 */
export function CaptureView(props: { store: PageStore; captures: readonly Capture[]; onBack(): void }) {
  let heading!: HTMLHeadingElement;
  const shown = () => {
    const list = playable(props.captures);
    return list[list.length - 1] ?? null;
  };
  const [at, setAt] = createSignal(0);
  const [side, setSide] = createSignal<Side>("base");
  const [playing, setPlaying] = createSignal(true);
  const [boxes, setBoxes] = createSignal(true);
  const frame = () => shown()?.frames[Math.min(at(), (shown()?.frames.length ?? 1) - 1)] ?? null;
  const step = (by: 1 | -1) => {
    const next = at() + by;
    if (next >= 0 && next < (shown()?.frames.length ?? 0)) setAt(next);
  };
  onSettled(() => {
    heading.focus();
    return listenToViewKeys({ step, escape: () => props.onBack() });
  });
  const ticking = setInterval(() => {
    if (untrack(playing)) setSide((s) => (s === "base" ? "head" : "base"));
  }, SIDE_MS);
  onCleanup(() => clearInterval(ticking));

  // Each side of the shown frame is read when the frame shows, once per capture, frame, and side.
  const reads = new Map<string, Promise<CaptureSide>>();
  const read = (capture: number, index: number, s: Side) => {
    const key = `${capture}/${index}/${s}`;
    let found = reads.get(key);
    if (!found) {
      found = props.store.captureSide(capture, index, s);
      found.catch(() => reads.delete(key));
      reads.set(key, found);
    }
    return found;
  };
  const [loaded, setLoaded] = createSignal<Partial<Record<Side, CaptureSide | { error: string }>>>({});
  createEffect(
    () => ({ capture: shown()?.id ?? null, index: at(), frame: frame() }),
    ({ capture, index, frame }) => {
      setLoaded({});
      if (capture === null || !frame || frame.problem) return;
      let current = true;
      for (const s of ["base", "head"] as const) {
        if (frame[s] === null) continue;
        read(capture, index, s).then(
          (got) => current && setLoaded((l) => ({ ...l, [s]: got })),
          (error: unknown) => current && setLoaded((l) => ({ ...l, [s]: { error: error instanceof Error ? error.message : String(error) } })),
        );
      }
      return () => {
        current = false;
      };
    },
  );

  const sideView = (f: CaptureFrame, s: Side) => {
    if (f[s] === null) return <p class="capture-missing">{s === "base" ? "Not there before the change." : "Gone after the change."}</p>;
    const got = loaded()[s];
    if (!got) return <p class="walk-muted">Loading…</p>;
    if ("error" in got) return <p class="capture-missing">Couldn't read it: {got.error}</p>;
    if (got.data_url) return <ImageSide url={got.data_url} frame={f} side={s} boxes={boxes()} />;
    return <TextSide text={got.text ?? ""} changed={(s === "base" ? f.base_changed : f.head_changed) ?? []} boxes={boxes()} />;
  };

  return (
    <section class="full-view capture-view" aria-labelledby="capture-heading">
      <ViewHead
        id="capture"
        detail={shown()?.summary ?? undefined}
        steps="step through the frames"
        headingRef={(element) => (heading = element)}
        onBack={() => props.onBack()}
      />
      <Show when={shown()} fallback={<p class="walk-muted">No capture has frames to play.</p>}>
        {(capture) => (
          <>
            <div class="capture-frames" role="group" aria-label="Frames">
              <For each={capture().frames} keyed={false}>
                {(f, index) => (
                  <Button aria-pressed={index === at() ? "true" : "false"} onClick={() => setAt(index)}>
                    {index + 1}. {f().title}
                  </Button>
                )}
              </For>
            </div>
            <Show when={frame()}>
              {(f) => (
                <div class="capture-player">
                  <div class="capture-controls" role="group" aria-label="Player">
                    <Button onClick={() => setPlaying(!playing())}>{playing() ? "Pause" : "Play"}</Button>
                    <For each={["base", "head"] as const}>
                      {(s) => (
                        <Button aria-pressed={side() === s ? "true" : "false"} onClick={() => (setPlaying(false), setSide(s))}>
                          {SIDE_NAME[s]}
                        </Button>
                      )}
                    </For>
                    <label class="capture-toggle">
                      <input type="checkbox" checked={boxes()} onChange={(event) => setBoxes(event.currentTarget.checked)} />
                      Red boxes on what differs
                    </label>
                    <span class="walk-muted" role="status">
                      {SIDE_NAME[side()]} · frame {at() + 1} of {capture().frames.length}
                    </span>
                  </div>
                  <Show when={f().problem} fallback={<div class="capture-side" data-side={side()}>{sideView(f(), side())}</div>}>
                    {(problem) => <p class="capture-missing">Whooper can't show this frame: {problem()}</p>}
                  </Show>
                  <div class="capture-about">
                    <h4>{f().title}</h4>
                    <Show when={f().note}>{(note) => <p>{note()}</p>}</Show>
                    <p class="walk-muted">
                      How: <code class="walk-code">{f().how}</code>
                    </p>
                    <Show when={f().kind === "image" && (f().boxes?.length ?? 0) === 0 && f().base !== null && f().head !== null && !f().problem}>
                      <p class="walk-muted">No pixel differs between the two sides.</p>
                    </Show>
                  </div>
                </div>
              )}
            </Show>
          </>
        )}
      </Show>
    </section>
  );
}
