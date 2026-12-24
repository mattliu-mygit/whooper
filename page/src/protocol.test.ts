import { describe, expect, it } from "vitest";
import manifest from "../../prompting-time-plugin.json";
import { callArgsRefusal, MAX_CALL_ARGS, MAX_CALL_ARGS_LENGTH, PROTOCOL_VERSION, readHostMessage, readPageMessage } from "./protocol";

describe("the page protocol", () => {
  it("is the one the manifest names", () => {
    expect(PROTOCOL_VERSION).toBe(manifest.page.protocol);
  });
});

describe("the page's messages, page protocol 2", () => {
  it("reads a host message only at version 2 with exactly its type's fields", () => {
    const good = [
      { version: 2, type: "result", reply_to: 3, json: { event: "COMMENT" } },
      { version: 2, type: "result", reply_to: 4, json: "posted the review\n" },
      { version: 2, type: "error", reply_to: 3, message: "whooper-draft: no run" },
      { version: 2, type: "error", message: "Prompting Time could not run the action." },
      { version: 2, type: "error", reply_to: 5, message: "Nothing ran: the confirmation was cancelled.", stage: "cancelled" },
      { version: 2, type: "error", reply_to: 6, message: "whooper-submit: nothing posted", stage: "preview", exit_code: 12, stderr: "whooper-submit: nothing posted\n" },
      { version: 2, type: "error", reply_to: 7, message: "half done", stage: "run", exit_code: null, stderr: "" },
      { version: 2, type: "open", route: "/reviews/20310727T010246Z-101" },
      { version: 2, type: "changed", files: ["runs/20310727T010246Z-101/drafts.json"] },
      { version: 2, type: "changed", files: null },
      { version: 2, type: "theme", mode: "light" },
      { version: 2, type: "theme", mode: "dark" },
    ];
    for (const message of good) expect(readHostMessage(message)).toEqual(message);
    for (const bad of [
      { version: 1, type: "open", route: "/reviews/r" },
      { version: 2, type: "status", status: {} },
      { version: 2, type: "result", reply_to: "3", json: null },
      { version: 2, type: "result", json: null },
      { version: 2, type: "error", reply_to: 1 },
      { version: 2, type: "error", message: "m", stage: "confirm" },
      { version: 2, type: "error", message: "m", exit_code: "11" },
      { version: 2, type: "error", message: "m", exit_code: 1.5 },
      { version: 2, type: "error", message: "m", stderr: null },
      { version: 2, type: "open", route: "reviews/r" },
      { version: 2, type: "open", route: "/reviews/r", extra: true },
      { version: 2, type: "changed", files: [1] },
      { version: 2, type: "theme", mode: "system" },
      { version: 2, type: "theme", mode: "dark", extra: true },
      "not an object",
      null,
    ]) {
      expect(readHostMessage(bad)).toBeNull();
    }
  });

  it("reads a page message as Prompting Time does before it runs anything", () => {
    const call = { version: 2, type: "call", id: 1, action: "draft", args: ["r", "include", "2"] };
    expect(readPageMessage(call)).toEqual(call);
    expect(readPageMessage({ version: 2, type: "ready" })).toEqual({ version: 2, type: "ready" });
    const openUrl = { version: 2, type: "open_url", id: 2, url: "https://github.com/example-org/widgets/pull/133" };
    expect(readPageMessage(openUrl)).toEqual(openUrl);
    const openFile = { version: 2, type: "open_file", id: 3, path: "/state/whooper/runs/r/description/1.png" };
    expect(readPageMessage(openFile)).toEqual(openFile);
    const start = { version: 2, type: "start", id: 4 };
    expect(readPageMessage(start)).toEqual(start);
    for (const bad of [
      { ...start, id: "4" },
      { ...start, plugin: "whooper" },
      { version: 2, type: "start" },
      { ...openFile, id: "3" },
      { ...openFile, path: ["/state"] },
      { ...openFile, url: "/state" },
      { version: 2, type: "open_file", id: 3 },
      { ...openUrl, id: "2" },
      { ...openUrl, url: 7 },
      { ...openUrl, args: [] },
      { version: 2, type: "open_url", id: 2 },
      { ...call, version: 1 },
      { ...call, id: undefined },
      { ...call, id: 1.5 },
      { ...call, action: "" },
      { ...call, args: ["r", 2] },
      { ...call, run_id: "r" },
      { version: 2, type: "ready", id: 1 },
      { version: 2, type: "change-draft", id: 1, run_id: "r", change: { op: "include", finding: "2" } },
    ]) {
      expect(readPageMessage(bad)).toBeNull();
    }
  });

  it("refuses a call past Prompting Time's argument limits in its words, which a call at them passes", () => {
    expect(callArgsRefusal(Array.from({ length: MAX_CALL_ARGS }, () => "x"))).toBeNull();
    expect(callArgsRefusal(["x".repeat(MAX_CALL_ARGS_LENGTH)])).toBeNull();
    expect(callArgsRefusal(Array.from({ length: 66 }, () => "x"))).toBe(
      "Prompting Time passes at most 64 arguments to one call, and this call has 66; nothing ran. Split it into calls of 64 or fewer.",
    );
    expect(callArgsRefusal(["x".repeat(MAX_CALL_ARGS_LENGTH), "y"])).toBe(
      "Prompting Time passes at most 65536 characters of arguments to one call, and this call's arguments hold 65537; nothing ran.",
    );
  });
});
