import { screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { describe, expect, it } from "vitest";
import { NAME_RUN, ORDERS_PATCH, RETRY_RUN } from "../fixtures";
import type { FindingsResult, Shown } from "../protocol";
import { fireEvent, openReview, SLOW, walkthrough } from "../test/review";

// Pierre draws a diff again from scratch when its file or comments are new objects, and the new
// lines start scrolled to their left edge: a long line scrolled right in a narrow window snapped
// back each time Prompting Time said a file changed. A live re-read that changes nothing a diff
// shows keeps every line it drew.

/** Every line the diffs in `root` drew. */
const drawnLines = (root: ParentNode = document) => [...root.querySelectorAll("diffs-container")].flatMap((host) => [...(host.shadowRoot?.querySelectorAll("[data-line]") ?? [])]);
/** Lets the re-read's reply land and any diff draw again. */
const settle = async () => {
  for (let i = 0; i < 5; i++) {
    flush();
    await new Promise((resolve) => setTimeout(resolve, 20));
  }
};

describe("a live re-read", () => {
  it("keeps the Diff's lines when the review didn't change, or only another file or a draft comment did", async () => {
    const ORDERS = "services/shop/internal/orders/";
    const findings: FindingsResult = {
      status: "reviewed",
      skip_reason: "",
      approval: { verdict: "approve_once_ci_passes", reason: "Both guards have tests." },
      findings: [{ id: "f1", path: `${ORDERS}field.go`, line: 23, side: "RIGHT", in_diff: true, title: "Say which field", draft: "**nit:** Name the parameter.", kind: "nit" }],
    };
    const RUN = "20310727T010246Z-101";
    const shown: Record<string, Partial<Shown>> = { [RUN]: { diff: ORDERS_PATCH, findings } };
    const host = openReview(RUN, {}, { shown });
    await screen.findByRole("region", { name: "Draft comment on field.go:23" }, SLOW);
    await waitFor(() => expect(drawnLines().length).toBeGreaterThan(0), SLOW);
    await settle();
    const lines = drawnLines();

    host.changed(null);
    await waitFor(() => expect(host.calls("show-review")).toHaveLength(2));
    await settle();
    expect(lines.every((line) => line.isConnected)).toBe(true);

    // sort.go's context line changes; field.go, the file on screen, is as it was.
    shown[RUN] = { ...shown[RUN], diff: ORDERS_PATCH.replace("path := order.Path", "path := order.Field") };
    expect(shown[RUN].diff).not.toBe(ORDERS_PATCH);
    host.changed([`runs/${RUN}/diff.patch`]);
    await waitFor(() => expect(host.calls("show-review")).toHaveLength(3));
    await settle();
    expect(lines.every((line) => line.isConnected)).toBe(true);

    host.changeFromElsewhere(RUN, "leave-out", "f1");
    await waitFor(() => expect(host.calls("draft").length).toBeGreaterThan(0));
    await waitFor(() => expect(screen.getByRole("region", { name: "Draft comment on field.go:23" })).toHaveTextContent("left out"));
    await settle();
    expect(lines.every((line) => line.isConnected)).toBe(true);
  }, 30_000);

  it("keeps the walkthrough's code when the review didn't change, and a file's code when a comment changed only another's", async () => {
    const host = openReview(RETRY_RUN);
    await walkthrough();
    await waitFor(() => expect(document.querySelectorAll("diffs-container").length).toBeGreaterThan(1), SLOW);
    await waitFor(() => expect([...document.querySelectorAll("diffs-container")].every((diff) => (diff.shadowRoot?.querySelectorAll("[data-line]").length ?? 0) > 0)).toBe(true), SLOW);
    await settle();
    const lines = drawnLines();

    host.changed(null);
    await waitFor(() => expect(host.calls("show-review")).toHaveLength(2));
    await settle();
    expect(lines.every((line) => line.isConnected)).toBe(true);

    // A comment added in client.rs draws client.rs again, with the comment, and leaves retry.rs as it was.
    const retryLines = drawnLines(document.querySelector('.walk-file[data-path="src/retry.rs"]')!);
    expect(retryLines.length).toBeGreaterThan(0);
    host.changeFromElsewhere(RETRY_RUN, "add", "src/client.rs", "RIGHT", "2", "Why five?");
    await screen.findByRole("region", { name: "Draft comment on client.rs:2" }, SLOW);
    await settle();
    expect(retryLines.every((line) => line.isConnected)).toBe(true);
  }, 30_000);

  it("keeps a place to look's code, shown under its card, when the review didn't change", async () => {
    const host = openReview(NAME_RUN);
    await walkthrough();
    fireEvent.click(within(screen.getByRole("listitem", { name: /^Place 1: / })).getByRole("button", { name: "Show code" }));
    const code = document.querySelector(".place-code")!;
    await waitFor(() => expect(drawnLines(code).length).toBeGreaterThan(0), SLOW);
    await settle();
    const lines = drawnLines(code);

    host.changed(null);
    await waitFor(() => expect(host.calls("show-review")).toHaveLength(2));
    await settle();
    expect(lines.every((line) => line.isConnected)).toBe(true);
  }, 30_000);
});
