// The arithmetic of the image viewer's zoom and pan, apart from the DOM so tests can give it sizes.
// The viewer draws the image at its natural size, centered in the stage, then moved by (x, y) pixels
// and scaled by `scale` around its center.

export interface View {
  scale: number;
  x: number;
  y: number;
}

export interface Size {
  width: number;
  height: number;
}

/** The smallest and largest scale, and how much one step of Zoom in or ⌘+ multiplies it by. */
export const MIN_SCALE = 0.1;
export const MAX_SCALE = 8;
export const STEP = 1.25;

/** v kept between low and high, with -0 as 0 so a view compares equal to one written with 0. */
const clamp = (v: number, low: number, high: number) => Math.min(Math.max(v, low), high) || 0;

/** The scale that shows the whole image in the stage, never past its natural size, so a small badge
 * stays sharp; 1 before the image or stage has a size. */
export function fitScale(image: Size, stage: Size): number {
  if (!image.width || !image.height || !stage.width || !stage.height) return 1;
  return Math.min(1, stage.width / image.width, stage.height / image.height);
}

/** The view fit to the stage, centered. */
export function fitView(image: Size, stage: Size): View {
  return { scale: fitScale(image, stage), x: 0, y: 0 };
}

/** view moved back so the image leaves no gap at a stage edge it covers: on an axis where the scaled
 * image is smaller than the stage it stays centered, else it may move until its edge meets the stage's. */
export function clampPan(view: View, image: Size, stage: Size): View {
  const room = (length: number, stageLength: number) => Math.max(0, (length * view.scale - stageLength) / 2);
  const x = room(image.width, stage.width);
  const y = room(image.height, stage.height);
  return { scale: view.scale, x: clamp(view.x, -x, x), y: clamp(view.y, -y, y) };
}

/** view at `scale`, kept between MIN_SCALE and MAX_SCALE, with the point of the image under `at`, a
 * point in the stage measured from its center, still under it, as a zoom toward the pointer does. */
export function zoomAt(view: View, scale: number, at: { x: number; y: number }, image: Size, stage: Size): View {
  const next = clamp(scale, MIN_SCALE, MAX_SCALE);
  const ratio = next / view.scale;
  return clampPan({ scale: next, x: at.x - (at.x - view.x) * ratio, y: at.y - (at.y - view.y) * ratio }, image, stage);
}
