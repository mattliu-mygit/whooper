import { describe, expect, it } from "vitest";
import { answerMarkdown, firstSentence, homePath, textParts } from "./text";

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

describe("textParts", () => {
  const terms = [
    { term: "saved view", definition: "A named copy of filters." },
    { term: "Case", definition: "One input of a Dataset." },
    { term: "view", definition: "Any page setup." },
  ];
  const marked = (text: string) => textParts(text, terms).filter((part) => part.term).map((part) => `${part.text}=${part.term!.term}`);

  it("marks each term's first use only, the longest term first, with a plural", () => {
    expect(marked("Saved views keep filters. A saved view and a view.")).toEqual(["Saved views=saved view", "view=view"]);
  });

  it("matches a term with a capital only as written, and none inside code or another word", () => {
    expect(marked("In this case, each `Case` row is a Case.")).toEqual(["Case=Case"]);
    expect(marked("A preview and a viewer.")).toEqual([]);
  });

  it("keeps every character of the text, in order", () => {
    const text = "Saved views keep `Case` rows; a Case is one input.";
    expect(textParts(text, terms).map((part) => (part.code ? `\`${part.text}\`` : part.text)).join("")).toBe(text);
    expect(textParts(text, [])).toEqual([{ text: "Saved views keep " }, { text: "Case", code: true }, { text: " rows; a Case is one input." }]);
  });
});

describe("a path with the home folder as ~", () => {
  it("shows a path in the home folder from ~, and any other path as it is", () => {
    expect(homePath("/Users/sam/code/widgets", "/Users/sam")).toBe("~/code/widgets");
    expect(homePath("/Users/sam/code/widgets", "/Users/sam/")).toBe("~/code/widgets");
    expect(homePath("/Users/sam", "/Users/sam")).toBe("~");
    // A folder whose name only starts with the home folder's is outside it.
    expect(homePath("/Users/samantha/widgets", "/Users/sam")).toBe("/Users/samantha/widgets");
    expect(homePath("/Users/Shared/widgets", "/Users/sam")).toBe("/Users/Shared/widgets");
    // Without a home, from an older Whooper or with HOME unset, or with / for one, every path stays whole.
    for (const home of [undefined, null, "", "/"]) expect(homePath("/Users/sam/code/widgets", home)).toBe("/Users/sam/code/widgets");
  });
});
