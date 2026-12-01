import { createEffect, createSignal, onCleanup, onSettled, Show, untrack } from "solid-js";
import { Button } from "@prompting-time/ui";
import { Portal } from "@solidjs/web";
import { createFeedback, FeedbackLine } from "../feedback";
import type { SavedImage } from "../protocol";
import { clampPan, fitScale, fitView, STEP, zoomAt, type Size, type View } from "./imageZoom";

/** One image the viewer steps through: its place among the description's saved images, its alt text,
 * and the type Whooper saved it as, such as image/png. */
export interface ViewerImage {
  index: number;
  alt: string;
  type: string;
}

/** How far an arrow key moves a zoomed image, as a share of the stage. */
const ARROW_PAN = 0.1;

/** Prompting Time opens no SVG in the Mac's default app, which for SVG is often a browser. */
const previewable = (type: string) => type !== "image/svg+xml";

/**
 * A PR description's image over the whole page: fit to the window at first, zoomed with Zoom in and
 * Zoom out, ⌘+ and ⌘−, the wheel, or a pinch, toward the pointer; ⌘0 or Fit fits it again, and a
 * double-click switches between fit and its own size. A zoomed image moves with a drag or the arrow
 * keys. j and k show the description's next and previous saved image, Esc or a click on the dark
 * part closes it, and the focus goes back where it was. Open in Preview asks Prompting Time to open
 * the saved file in the Mac's default app; Open on GitHub opens the PR.
 */
export function ImageViewer(props: {
  images: readonly ViewerImage[];
  /** The place in `images` of the image the user clicked. */
  start: number;
  load(index: number): Promise<SavedImage>;
  openFile(path: string): Promise<void>;
  openUrl(url: string): Promise<void>;
  prUrl: string;
  /** What takes the focus back once the viewer closes: the image's button, which WebKit does not
   * focus on a click. */
  opener: HTMLElement | null;
  onClose(): void;
}) {
  const [at, setAt] = createSignal(untrack(() => props.start));
  const [saved, setSaved] = createSignal<SavedImage | null>(null);
  const [failed, setFailed] = createSignal<string | null>(null);
  const [view, setView] = createSignal<View>({ scale: 1, x: 0, y: 0 });
  // Whether the view follows the window's size, as it does until the user zooms or moves the image.
  let fitted = true;
  const feedback = createFeedback();
  const image = () => props.images[at()];
  let root: HTMLDivElement | undefined;
  let stage: HTMLDivElement | undefined;
  let shown: HTMLImageElement | undefined;
  const opener = untrack(() => props.opener);

  const imageSize = (): Size => ({ width: shown?.naturalWidth ?? 0, height: shown?.naturalHeight ?? 0 });
  const stageSize = (): Size => ({ width: stage?.clientWidth ?? 0, height: stage?.clientHeight ?? 0 });
  const fit = () => {
    fitted = true;
    setView(fitView(imageSize(), stageSize()));
  };
  const show = (next: View) => {
    if (next.scale !== view().scale || next.x !== view().x || next.y !== view().y) fitted = false;
    setView(next);
  };
  /** A point of the stage measured from its center, where a zoom from the pointer keeps the image still. */
  const point = (event: { clientX: number; clientY: number }) => {
    const rect = stage!.getBoundingClientRect();
    return { x: event.clientX - rect.left - rect.width / 2, y: event.clientY - rect.top - rect.height / 2 };
  };
  const zoomTo = (scale: number, from = { x: 0, y: 0 }) => show(zoomAt(view(), scale, from, imageSize(), stageSize()));
  const pan = (dx: number, dy: number) => show(clampPan({ ...view(), x: view().x + dx, y: view().y + dy }, imageSize(), stageSize()));
  const step = (by: 1 | -1) => {
    const next = at() + by;
    if (next >= 0 && next < props.images.length) setAt(next);
  };

  // Each image the viewer shows is read when it shows, from the description's reads.
  createEffect(
    () => ({ index: props.images[at()].index, load: props.load }),
    ({ index, load }) => {
      setSaved(null);
      setFailed(null);
      feedback.clear();
      let current = true;
      load(index).then(
        (read) => current && setSaved(read),
        (error: unknown) => current && setFailed(error instanceof Error ? error.message : String(error)),
      );
      return () => {
        current = false;
      };
    },
  );

  const keys = (event: KeyboardEvent) => {
    const command = event.metaKey || event.ctrlKey;
    let handled = true;
    if (event.key === "Escape") props.onClose();
    else if (event.key === "Tab") trapFocus(event);
    else if (command && (event.key === "=" || event.key === "+")) zoomTo(view().scale * STEP);
    else if (command && event.key === "-") zoomTo(view().scale / STEP);
    else if (command && event.key === "0") fit();
    else if (command || event.altKey) handled = false;
    else if (event.key === "j") step(1);
    else if (event.key === "k") step(-1);
    else if (event.key.startsWith("Arrow")) {
      const { width, height } = stageSize();
      const by = { ArrowLeft: [1, 0], ArrowRight: [-1, 0], ArrowUp: [0, 1], ArrowDown: [0, -1] }[event.key];
      if (by) pan(by[0] * width * ARROW_PAN, by[1] * height * ARROW_PAN);
      else handled = false;
    } else handled = false;
    if (handled && event.key !== "Tab") {
      event.preventDefault();
      event.stopPropagation();
    }
  };
  /** Keeps Tab and Shift-Tab among the viewer's buttons, as a modal dialog does. */
  const trapFocus = (event: KeyboardEvent) => {
    const controls = [...root!.querySelectorAll<HTMLElement>("button:not(:disabled)")];
    if (controls.length === 0) return;
    const first = controls[0];
    const last = controls[controls.length - 1];
    const inside = controls.includes(document.activeElement as HTMLElement);
    if (event.shiftKey ? !inside || document.activeElement === first : !inside || document.activeElement === last) {
      event.preventDefault();
      (event.shiftKey ? last : first).focus();
    }
  };

  // A drag moves a zoomed image; a click on the dark part, not ending a drag, closes the viewer.
  let drag: { x: number; y: number; from: View } | null = null;
  let dragged = false;
  const down = (event: PointerEvent) => {
    if (event.button !== 0 || !shown) return;
    // Else WebKit starts selecting or dragging the image after the first move and cancels the pointer.
    event.preventDefault();
    drag = { x: event.clientX, y: event.clientY, from: view() };
    dragged = false;
    stage!.setPointerCapture?.(event.pointerId);
  };
  const move = (event: PointerEvent) => {
    if (!drag) return;
    const dx = event.clientX - drag.x;
    const dy = event.clientY - drag.y;
    if (Math.abs(dx) + Math.abs(dy) > 3) dragged = true;
    if (dragged) show(clampPan({ ...drag.from, x: drag.from.x + dx, y: drag.from.y + dy }, imageSize(), stageSize()));
  };
  const up = () => {
    drag = null;
  };

  onSettled(() => {
    root?.focus();
    const resized = () => (fitted ? fit() : setView(clampPan(view(), imageSize(), stageSize())));
    // A wheel zooms in the viewer, and WebKit pinches as gesture events; both would otherwise scroll
    // or zoom the page, so their listeners are not passive.
    const wheel = (event: WheelEvent) => {
      event.preventDefault();
      const delta = event.deltaY * (event.deltaMode === 1 ? 16 : 1);
      zoomTo(view().scale * Math.exp(-delta * (event.ctrlKey ? 0.01 : 0.002)), point(event));
    };
    let pinchFrom = 1;
    const gestureStart = (event: Event) => {
      event.preventDefault();
      pinchFrom = view().scale;
    };
    const gesture = (event: Event) => {
      event.preventDefault();
      const pinch = event as Event & { scale: number; clientX: number; clientY: number };
      zoomTo(pinchFrom * pinch.scale, point(pinch));
    };
    window.addEventListener("resize", resized);
    stage!.addEventListener("wheel", wheel, { passive: false });
    stage!.addEventListener("gesturestart", gestureStart);
    stage!.addEventListener("gesturechange", gesture);
    return () => {
      window.removeEventListener("resize", resized);
      stage?.removeEventListener("wheel", wheel);
      stage?.removeEventListener("gesturestart", gestureStart);
      stage?.removeEventListener("gesturechange", gesture);
    };
  });
  onCleanup(() => {
    if (opener?.isConnected) opener.focus();
  });

  const caption = () => image().alt || "Image without a description";
  // Read again whenever the view changes, which every zoom, move, and image load sets.
  const pannable = () => view().scale * imageSize().width > stageSize().width + 0.5 || view().scale * imageSize().height > stageSize().height + 0.5;
  const atFit = () => Math.abs(view().scale - fitScale(imageSize(), stageSize())) < 0.001;
  return (
    <Portal>
      <div
        class="viewer"
        role="dialog"
        aria-modal="true"
        aria-label={caption()}
        tabindex="-1"
        ref={(element: HTMLDivElement) => (root = element)}
        onKeyDown={keys}
        onClick={(event) => {
          if (event.target === root) props.onClose();
        }}
      >
        <div
          class={pannable() ? "viewer-stage viewer-pannable" : "viewer-stage"}
          ref={(element: HTMLDivElement) => (stage = element)}
          onPointerDown={down}
          onPointerMove={move}
          onPointerUp={up}
          onPointerCancel={up}
          onClick={(event) => {
            if (event.target === stage && !dragged) props.onClose();
          }}
        >
          <Show
            when={saved()}
            fallback={
              <p class="viewer-note">
                {failed() === null ? "Loading image…" : `Image not loaded: ${failed()}`}
              </p>
            }
          >
            {(read) => (
              <img
                class="viewer-image"
                src={read().data_url}
                alt={image().alt}
                draggable={false}
                style={{ transform: `translate(-50%, -50%) translate(${view().x}px, ${view().y}px) scale(${view().scale})` }}
                ref={(element: HTMLImageElement) => (shown = element)}
                onLoad={fit}
                onDblClick={(event) => (atFit() ? zoomTo(fitScale(imageSize(), stageSize()) >= 1 ? 2 : 1, point(event)) : fit())}
              />
            )}
          </Show>
        </div>
        <div class="viewer-bar">
          <p class="viewer-caption">
            {caption()}
            <Show when={props.images.length > 1}>
              <span class="viewer-count">
                {" "}· {at() + 1} of {props.images.length}
              </span>
            </Show>
          </p>
          <div class="viewer-actions">
            <Button onClick={() => zoomTo(view().scale / STEP)}>Zoom out</Button>
            <span class="viewer-scale">{Math.round(view().scale * 100)}%</span>
            <Button onClick={() => zoomTo(view().scale * STEP)}>Zoom in</Button>
            <Button onClick={fit} disabled={atFit() && view().x === 0 && view().y === 0}>
              Fit
            </Button>
            <Show when={previewable(image().type) && saved()?.path}>
              {(path) => (
                <Button
                  disabled={feedback.pending()}
                  onClick={() => void feedback.run("Opening it in Preview…", async () => (await props.openFile(path()), {}))}
                >
                  Open in Preview
                </Button>
              )}
            </Show>
            <Button disabled={feedback.pending()} onClick={() => void feedback.run("Opening it on GitHub…", async () => (await props.openUrl(props.prUrl), {}))}>
              Open on GitHub
            </Button>
            <Button onClick={() => props.onClose()}>Close</Button>
          </div>
          <p class="viewer-keys">
            <Show when={props.images.length > 1}>
              <kbd>j</kbd> <kbd>k</kbd> other images ·{" "}
            </Show>
            <kbd>⌘+</kbd> <kbd>⌘−</kbd> or the wheel zoom · <kbd>⌘0</kbd> fits · drag or arrows move · <kbd>Esc</kbd> closes
          </p>
          <FeedbackLine feedback={feedback} held={false} />
        </div>
      </div>
    </Portal>
  );
}
