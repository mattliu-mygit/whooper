import { describe, expect, it } from "vitest";
import { firstSentence } from "./text";

describe("a place's first sentence", () => {
  it("ends at the first sentence's period, question mark, or exclamation mark", () => {
    expect(firstSentence("The cursor skips equal timestamps. A test pins it.")).toEqual(["The cursor skips equal timestamps.", "A test pins it."]);
    expect(firstSentence("Does the retry bind attributes? The base did not.")).toEqual(["Does the retry bind attributes?", "The base did not."]);
    expect(firstSentence("It says \"done.\" Then it fails.")).toEqual(["It says \"done.\"", "Then it fails."]);
    expect(firstSentence("Validates at the oldest lock. `init` resolves it.")).toEqual(["Validates at the oldest lock.", "`init` resolves it."]);
    expect(firstSentence("Two branches never run. test_gaps.json lists more.")).toEqual(["Two branches never run.", "test_gaps.json lists more."]);
  });

  it("keeps versions, file names, abbreviations, and code inside one sentence", () => {
    const one = [
      "The root locks provider 7.17.0, the oldest of the 16, so it validates.",
      "Read main.tf and sa_iam.tf, which grant it.",
      "Some callers (e.g. Export) still page by offset.",
      "Calls `a. B` before it returns.",
    ];
    for (const text of one) expect(firstSentence(text)).toEqual([text, ""]);
  });

  it("trims a one-sentence text", () => {
    expect(firstSentence("  Pages by cursor.  ")).toEqual(["Pages by cursor.", ""]);
  });
});
