import { flush } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ASK_WIDTH, createAskWidth, fitAskWidth } from "./askWidth";

/** A localStorage that keeps its items in a map. */
function memoryStorage() {
  const items = new Map<string, string>();
  return {
    getItem: (key: string) => items.get(key) ?? null,
    setItem: (key: string, value: string) => void items.set(key, value),
    items,
  } as unknown as Storage & { items: Map<string, string> };
}

describe("the Ask panel's width", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("fits a width between 320 pixels and 70% of the window, or 320 in a window too narrow for both", () => {
    expect(fitAskWidth(420, 1440)).toBe(420);
    expect(fitAskWidth(100, 1440)).toBe(ASK_WIDTH.min);
    expect(fitAskWidth(5000, 1440)).toBe(1008);
    expect(fitAskWidth(5000, 960)).toBe(672);
    expect(fitAskWidth(420, 400)).toBe(320);
  });

  it("keeps the width in localStorage where the page has it, for the next page load", () => {
    const storage = memoryStorage();
    vi.stubGlobal("localStorage", storage);
    const first = createAskWidth();
    expect(first.width()).toBe(ASK_WIDTH.initial);
    first.save(512.4);
    flush();
    expect(first.width()).toBe(512);
    expect(storage.items.get("whooper.ask-width")).toBe("512");
    expect(createAskWidth().width()).toBe(512);
  });

  it("keeps the width in memory where localStorage throws, as in Prompting Time's opaque origin", () => {
    vi.stubGlobal("localStorage", {
      getItem: () => {
        throw new DOMException("The operation is insecure.", "SecurityError");
      },
      setItem: () => {
        throw new DOMException("The operation is insecure.", "SecurityError");
      },
    });
    const width = createAskWidth();
    expect(width.width()).toBe(ASK_WIDTH.initial);
    expect(width.kept()).toBeNull();
    width.save(600);
    flush();
    expect(width.width()).toBe(600);
    expect(width.kept()).toBe(600);
  });

  it("shows a drag's width without keeping it, and starts at 420 for a stored width that is not a number", () => {
    const storage = memoryStorage();
    storage.setItem("whooper.ask-width", "wide");
    vi.stubGlobal("localStorage", storage);
    const width = createAskWidth();
    expect(width.width()).toBe(ASK_WIDTH.initial);
    width.preview(700);
    flush();
    expect(width.width()).toBe(700);
    expect(width.kept()).toBeNull();
  });
});
