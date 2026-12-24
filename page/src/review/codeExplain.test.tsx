import { screen, waitFor, within } from "@testing-library/dom";
import { parsePatchFiles } from "solid-ditto";
import { describe, expect, it } from "vitest";
import { NAME_RUN, REGIONS_PATCH } from "../fixtures";
import { scanFile } from "../regions";
import { explainUnits } from "./CodeExplain";
import { fireEvent, openReview, SLOW, walkthrough } from "../test/review";
import { getStatus } from "../test/status";

// Explain this code: a row under each changed function in the Diff that opens into a card, written
// by whooper explain-code on the first click.

const RUN = "20310727T010246Z-101";
const GO = "internal/evaluations/handler.go";
const fileOf = (path: string) => parsePatchFiles(REGIONS_PATCH).flatMap((patch) => patch.files).find((file) => file.name === path)!;
const card = () => document.querySelector<HTMLElement>(`article[data-path="${GO}"]`)!;
const cssOf = () => [...card().querySelector("diffs-container")!.shadowRoot!.querySelectorAll("style")].map((style) => style.textContent).join("\n");
const rows = () => [...card().querySelectorAll<HTMLButtonElement>(".code-explain-lens")].map((row) => row.textContent);

/** What the fake's explain-code waits on: each call waits until release() lets the next go. */
function held() {
  let release = () => {};
  const wait = (action: string) =>
    action === "explain-code" ? new Promise<void>((resolve) => (release = resolve)) : undefined;
  return { wait, release: () => release() };
}

const EXPLANATION = {
  does: "Reads `?limit=` from the request and returns how many evaluations one page shows.",
  changed: "Refuses a limit under 1 or over 200 with an error, where it passed any number on.",
  callers: [
    { path: GO, line: 54, name: "Handler.List", effect: "Answers 400 with the error for `?limit=500`." },
    { path: "internal/evaluations/export.go", line: 12, name: "Export", effect: "Now fails an export asked for 500 rows." },
  ],
  questions: ["What does `?limit=0` return now?", "Does any client send more than 200?"],
};

async function openGo(options: Parameters<typeof openReview>[2] = {}) {
  const host = openReview(RUN, { diff: REGIONS_PATCH }, { codeExplanation: () => EXPLANATION, ...options });
  fireEvent.click(await screen.findByRole("button", { name: /handler\.go/ }, SLOW));
  await waitFor(() => expect(rows().length).toBeGreaterThan(0), SLOW);
  return host;
}

describe("Explain this code", () => {
  it("has a row for each function, type, and constant the change touches, and one for each hunk a file in another language has", async () => {
    const file = fileOf(GO);
    const units = (scan: Awaited<ReturnType<typeof scanFile>>, path = GO) => explainUnits(path, file, scan).map((unit) => [unit.name, unit.start, unit.end, unit.line]);
    // The imports changed too, but a reader skips them.
    expect(units(await scanFile(file, GO))).toEqual([
      ["maxLimit", 39, 39, 39],
      ["parseLimit", 41, 51, 41],
      ["Handler.List", 53, 67, 54],
      ["Handler.PassRates", 83, 96, 84],
      ["parseKs", 98, 108, 98],
    ]);
    // Without the outline, as for a Rust file, each hunk gets one row, under its first changed line.
    expect(units(null, "handler.rs")).toEqual([
      ["lines 2–11", 2, 11, 5],
      ["lines 36–67", 36, 67, 39],
      ["lines 80–112", 80, 112, 83],
    ]);
    // A suggested question quotes the function's lines.
    expect(explainUnits(GO, file, await scanFile(file, GO))[1].code.split("\n")[0]).toBe("func parseLimit(r *http.Request) (int, error) {");
  });

  it("explains a function on a click, with its callers as links and its questions sent to Ask, and shows the saved explanation again at once", async () => {
    const hold = held();
    const host = await openGo({ wait: hold.wait });
    expect(rows()).toEqual(["?Explain maxLimit", "?Explain parseLimit", "?Explain Handler.List", "?Explain Handler.PassRates", "?Explain parseKs"]);
    const row = within(card()).getByRole("button", { name: /Explain parseLimit/ });
    expect(row).toHaveAttribute("aria-expanded", "false");

    // A click opens the card and starts explaining, with Stop.
    fireEvent.click(row);
    expect(row).toHaveAttribute("aria-expanded", "true");
    const explained = within(card()).getByRole("region", { name: "What parseLimit does" });
    await waitFor(() => expect(explained).toHaveTextContent(/Explaining parseLimit… \d+ s/));
    expect(within(explained).getByRole("button", { name: "Stop" })).toBeInTheDocument();
    // Screen readers read the words, which never say busy, without Stop, and not the clock's ticks.
    const working = getStatus(explained);
    expect(working).toHaveTextContent(/^Explaining parseLimit…/);
    expect(working).not.toHaveAttribute("aria-busy");
    expect(working).not.toContainElement(within(explained).getByRole("button", { name: "Stop" }));
    expect(within(working).getByRole("timer")).toHaveTextContent(/^\d+ s$/);
    expect(host.calls("explain-code")).toEqual([[RUN, "--file", GO, "--name", "parseLimit", "--lines", "41-51"]]);
    await waitFor(() => expect(within(explained).getByRole("list", { name: "What the agent did so far" })).toHaveTextContent("Reading github.json"));

    hold.release();
    await waitFor(() => expect(explained).toHaveTextContent("What it does"), SLOW);
    expect(explained).toHaveTextContent("Reads ?limit= from the request");
    expect(explained).toHaveTextContent("What this PR changedRefuses a limit under 1");
    expect(explained).toHaveTextContent(/Explained at \w{7}\./);

    // A caller the diff shows jumps to its line; one it doesn't opens on GitHub at the review's head.
    // Each link names a file and line, so it keeps the code's font.
    expect(within(explained).getByRole("button", { name: "handler.go:54" })).toHaveClass("walk-link", "walk-link-code");
    fireEvent.click(within(explained).getByRole("button", { name: "handler.go:54" }));
    await waitFor(() => expect(cssOf()).toContain('[data-line="54"]'));
    fireEvent.click(within(explained).getByRole("button", { name: "export.go:12 on GitHub" }));
    await waitFor(() => expect(host.opened.at(-1)).toMatch(/^https:\/\/github\.com\/example-org\/widgets\/blob\/\w+\/internal\/evaluations\/export\.go#L12$/));

    // A suggested question goes to the Ask panel with the function's code and line attached.
    fireEvent.click(within(explained).getByRole("button", { name: "What does ?limit=0 return now?" }));
    await waitFor(() => expect(host.calls("ask")).toHaveLength(1));
    const [ask] = host.calls("ask");
    expect(ask.slice(0, 2)).toEqual([RUN, "What does `?limit=0` return now?"]);
    expect(ask[ask.indexOf("--from") + 1]).toBe(`${GO}:41`);
    expect(ask[ask.indexOf("--quote") + 1]).toMatch(/^func parseLimit\(r \*http\.Request\) \(int, error\) \{\n/);
    expect(await screen.findByRole("complementary", { name: /Ask/ }, SLOW)).toBeInTheDocument();

    // Esc closes the card, back on its row; opening it again shows the saved explanation at once.
    fireEvent.keyDown(explained, { key: "Escape" });
    expect(row).toHaveAttribute("aria-expanded", "false");
    expect(row).toHaveTextContent("Explain parseLimit · saved");
    expect(document.activeElement).toBe(row);
    fireEvent.click(row);
    expect(within(card()).getByRole("region", { name: "What parseLimit does" })).toHaveTextContent("What it does");
    expect(host.calls("explain-code")).toHaveLength(1);
  }, 30_000);

  it("stops an explanation, saving none, and offers to try again", async () => {
    const hold = held();
    const host = await openGo({ wait: hold.wait });
    fireEvent.click(within(card()).getByRole("button", { name: /Explain parseKs/ }));
    const explained = within(card()).getByRole("region", { name: "What parseKs does" });
    fireEvent.click(await within(explained).findByRole("button", { name: "Stop" }));
    await waitFor(() => expect(explained).toHaveTextContent("Stopped before it finished; nothing was saved."));
    expect(host.calls("explain-code").at(-1)).toEqual([RUN, "--file", GO, "--name", "parseKs", "--stop"]);
    // The stopped call ends; its error says no more than the card does.
    hold.release();
    await waitFor(() => expect(host.calls("show-review").length).toBeGreaterThan(2));
    expect(explained).toHaveTextContent("Stopped before it finished; nothing was saved.");
    fireEvent.click(within(explained).getByRole("button", { name: "Try again" }));
    await waitFor(() => expect(explained).toHaveTextContent("Reading github.json"));
    hold.release();
    await waitFor(() => expect(explained).toHaveTextContent("What it does"), SLOW);
  }, 30_000);

  it("explains a function in the walkthrough's code too, where a caller in the diff opens the Diff at its line", async () => {
    const create = "internal/projects/create.go";
    openReview(NAME_RUN, {}, { codeExplanation: () => ({ ...EXPLANATION, callers: [{ path: create, line: 12, name: "Create", effect: "Fails a name with spaces." }] }) });
    await walkthrough();
    const code = () => screen.getByRole("tabpanel").querySelector<HTMLElement>(".place-code")!;
    const row = await waitFor(() => within(code()).getByRole("button", { name: /^Explain Create/ }), SLOW);
    fireEvent.click(row);
    const explained = within(code()).getByRole("region", { name: "What Create does" });
    await waitFor(() => expect(explained).toHaveTextContent("What it does"), SLOW);
    fireEvent.click(within(explained).getByRole("button", { name: "create.go:12" }));
    // The Diff opens on the file, with the line in view and highlighted.
    const card = await waitFor(() => document.querySelector<HTMLElement>(`article[data-path="${create}"]`)!, SLOW);
    await waitFor(() => expect([...card.querySelector("diffs-container")!.shadowRoot!.querySelectorAll("style")].map((style) => style.textContent).join("\n")).toContain('[data-line="12"]'), SLOW);
  }, 30_000);
});
