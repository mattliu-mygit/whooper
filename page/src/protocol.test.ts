import { describe, expect, it } from "vitest";
import manifest from "../../prompting-time-plugin.json";
import { PROTOCOL_VERSION } from "solid-ditto/plugin-page";

describe("the page protocol", () => {
  it("is the one the manifest names", () => {
    expect(PROTOCOL_VERSION).toBe(manifest.page.protocol);
  });
});
