import { describe, expect, it } from "vitest";
import { answerMarkdown, firstSentence } from "./text";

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

describe("an answer's Markdown", () => {
  it("turns lines of box-drawing dashes into thin rules, keeping a label in bold, but not inside code blocks", () => {
    const insight = "`★ Insight ─────────────────────────────────────`\n- A point.\n`─────────────────────────────────────────────────`";
    expect(answerMarkdown(`Done.\n\n${insight}`)).toBe("Done.\n\n\n---\n\n**★ Insight**\n\n- A point.\n\n---\n");
    // A line right below a paragraph still becomes a rule, not that paragraph's heading underline.
    expect(answerMarkdown("Text\n─────")).toBe("Text\n\n---\n");
    const fenced = "````markdown\n`─────`\n```\n`─────`\n```\n````\n`─────`";
    expect(answerMarkdown(fenced)).toBe("````markdown\n`─────`\n```\n`─────`\n```\n````\n\n---\n");
    expect(answerMarkdown("~~~\n─────\n~~~")).toBe("~~~\n─────\n~~~");
    // Other text stays as written, two dashes and Markdown's own rules among it.
    for (const text of ["a ── b", "──", "---", "`code`", "Use `─` to draw."]) expect(answerMarkdown(text)).toBe(text);
  });
});
