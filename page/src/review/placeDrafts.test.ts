import { describe, expect, it } from "vitest";
import { NAME_PATCH, RETRY_PATCH } from "../fixtures";
import { readPatch } from "../patch";
import { checkDrafts, diffLines, lineAt, parseDrafts } from "./placeDrafts";

describe("parseDrafts", () => {
  it("reads each draft under its place heading, and a reply without headings as one draft for the message", () => {
    const reply = ["### `src/retry.rs:7`", "**issue:** No cap.", "", "### src/client.rs:2 (a removed line)", "Was three.", "", "### Review message", "Approving once it's capped."].join("\n");
    expect(parseDrafts(reply)).toEqual([
      { at: { path: "src/retry.rs", line: 7, side: "RIGHT" }, text: "**issue:** No cap." },
      { at: { path: "src/client.rs", line: 2, side: "LEFT" }, text: "Was three." },
      { at: null, text: "Approving once it's capped." },
    ]);
    expect(parseDrafts("Just a message.\n\n### Not a place\nStill the message.")).toEqual([{ at: null, text: "Just a message.\n\n### Not a place\nStill the message." }]);
  });
});

describe("checkDrafts", () => {
  it("keeps a line inside a hunk, moves one a few lines off to the nearest, and sends one far off or in no file to the message, saying why", () => {
    const checked = checkDrafts(RETRY_PATCH, [
      { at: { path: "src/retry.rs", line: 7, side: "RIGHT" }, text: "a" },
      { at: { path: "src/retry.rs", line: 10, side: "RIGHT" }, text: "b" },
      { at: { path: "src/client.rs", line: 40, side: "RIGHT" }, text: "c" },
      { at: { path: "src/server.rs", line: 3, side: "RIGHT" }, text: "d" },
      { at: { path: "retry.rs", line: 2, side: "RIGHT" }, text: "e" },
    ]);
    expect(checked).toEqual([
      { place: { kind: "line", path: "src/retry.rs", line: 7, side: "RIGHT" }, text: "a", note: null },
      { place: { kind: "line", path: "src/retry.rs", line: 8, side: "RIGHT" }, text: "b", note: "Moved from line 10 to 8, the nearest line in the diff." },
      { place: { kind: "message" }, text: "c", note: "Line 40 of client.rs isn't in the diff, so this goes in the review message." },
      { place: { kind: "message" }, text: "d", note: "src/server.rs:3 isn't in this PR's diff, so this goes in the review message." },
      { place: { kind: "line", path: "src/retry.rs", line: 2, side: "RIGHT" }, text: "e", note: null },
    ]);
  });
});

describe("diffLines", () => {
  it("lists a file's lines with their sign, side, and number, as the Move menu and the preview show them", () => {
    const create = readPatch(NAME_PATCH).files.find((f) => f.path === "internal/projects/create.go")!;
    expect(diffLines(create).slice(0, 4)).toEqual([
      { side: "RIGHT", line: 10, sign: " ", text: "func Create(name string) (*Project, error) {" },
      { side: "LEFT", line: 11, sign: "−", text: "\tbucket := slugify(name)" },
      { side: "LEFT", line: 12, sign: "−", text: "\treturn newProject(name, bucket)" },
      { side: "RIGHT", line: 11, sign: "+", text: "\tif err := ValidateName(name); err != nil {" },
    ]);
    expect(lineAt(readPatch(NAME_PATCH).files, { kind: "line", path: "internal/projects/create.go", side: "RIGHT", line: 14 })?.text).toBe("\treturn newProject(name, name)");
  });
});
