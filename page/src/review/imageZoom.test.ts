import { describe, expect, it } from "vitest";
import { clampPan, fitScale, fitView, MAX_SCALE, MIN_SCALE, zoomAt } from "./imageZoom";

const SHOT = { width: 1600, height: 900 };
const STAGE = { width: 800, height: 600 };

describe("the image viewer's zoom", () => {
  it("fits a large image to the stage and leaves a small one at its own size", () => {
    expect(fitScale(SHOT, STAGE)).toBe(0.5);
    expect(fitScale({ width: 90, height: 20 }, STAGE)).toBe(1);
    expect(fitScale({ width: 400, height: 1200 }, STAGE)).toBe(0.5);
    // Before the image or the stage has a size.
    expect(fitScale({ width: 0, height: 0 }, STAGE)).toBe(1);
    expect(fitView(SHOT, STAGE)).toEqual({ scale: 0.5, x: 0, y: 0 });
  });

  it("keeps the point under the pointer still while it zooms, between the smallest and largest scale", () => {
    // At 1, the image's right edge is 800 px right of the stage's center; zooming to 2 there keeps it there.
    const view = zoomAt({ scale: 1, x: 0, y: 0 }, 2, { x: 300, y: 0 }, SHOT, STAGE);
    expect(view).toEqual({ scale: 2, x: -300, y: 0 });
    expect(zoomAt({ scale: 1, x: 0, y: 0 }, 100, { x: 0, y: 0 }, SHOT, STAGE).scale).toBe(MAX_SCALE);
    expect(zoomAt({ scale: 1, x: 0, y: 0 }, 0.001, { x: 0, y: 0 }, SHOT, STAGE)).toEqual({ scale: MIN_SCALE, x: 0, y: 0 });
  });

  it("moves a zoomed image only until its edge meets the stage's, and keeps a smaller one centered", () => {
    // At 1 the 1600 x 900 image passes the 800 x 600 stage by 400 px on each side and 150 above and below.
    expect(clampPan({ scale: 1, x: 1000, y: -1000 }, SHOT, STAGE)).toEqual({ scale: 1, x: 400, y: -150 });
    expect(clampPan({ scale: 1, x: -120, y: 40 }, SHOT, STAGE)).toEqual({ scale: 1, x: -120, y: 40 });
    // At 0.5 it is 800 x 450: as wide as the stage and shorter, so it can't move.
    expect(clampPan({ scale: 0.5, x: 30, y: -30 }, SHOT, STAGE)).toEqual({ scale: 0.5, x: 0, y: 0 });
  });
});
