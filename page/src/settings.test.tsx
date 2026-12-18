import { fireEvent as dom, screen, waitFor, within } from "@testing-library/dom";
import { leafFields } from "solid-ditto";
import { flush } from "solid-js";
import { describe, expect, it } from "vitest";
import * as fixtures from "./fixtures";
import { appliesWhen } from "./Settings";
import { boundsProblem, FIELDS } from "./settingsForm";
import { renderWithFakeHost } from "./test/connect";

// Solid applies updates in a microtask, so each event is followed by flush() to see its effect.
const fireEvent = {
  click: (element: Element) => (dom.click(element), flush()),
  input: (element: Element, value: string) => (dom.input(element, { target: { value } }), flush()),
  change: (element: Element, init: object) => (dom.change(element, init), flush()),
};

const field = (name: string | RegExp, group?: string) =>
  (group ? within(screen.getByRole("group", { name: group })) : screen).getByLabelText(name) as HTMLInputElement;
const save = () => screen.getByRole("button", { name: "Save" });
const search = (query: string) => fireEvent.input(screen.getByRole("searchbox", { name: "Search settings" }), query);
const TOTAL = leafFields(FIELDS).length;

async function openSettings(settings?: Record<string, unknown>) {
  const host = renderWithFakeHost({ openOnReady: "/", settings });
  await screen.findByRole("list", { name: "Ready to approve" });
  fireEvent.click(within(screen.getByRole("navigation", { name: "Whooper" })).getByRole("button", { name: "Settings" }));
  expect(await screen.findByRole("heading", { name: "Settings" })).toBeInTheDocument();
  await screen.findByRole("form", { name: "Whooper settings" });
  await waitFor(() => expect(field("Poll every")).toHaveValue(15));
  return host;
}

describe("the Settings tab", () => {
  it("shows the settings get-settings prints, in the schema's groups, at /settings", async () => {
    const host = await openSettings();
    expect(within(screen.getByRole("navigation", { name: "Whooper" })).getByRole("button", { name: "Settings" })).toHaveAttribute("aria-current", "page");
    expect(field("Start")).toHaveValue("10:00");
    expect(field("Mon")).toBeChecked();
    expect(field("Sat")).not.toBeChecked();
    expect(field("AI")).toHaveValue("Claude Code");
    expect(field("Reviews", "Advanced")).toHaveValue("Same as above");
    expect(field("Review model", "Devin")).toHaveValue("claude-opus-4-high");
    expect(field("Review skills")).toHaveValue("code-review");
    expect(field("Reviews at once on this Mac")).toHaveValue(3);
    expect(field("Reviews at once on a provider")).toHaveValue(5);
    // Left out of config.toml with no default, so it shows empty and saves nothing.
    expect(field("Most one review may spend")).toHaveValue(null);
    expect(save()).toBeDisabled();
    expect(host.calls("get-settings")).toEqual([[]]);
  });

  it("says inline why a value would be refused, and saves nothing until none is", async () => {
    const host = await openSettings();
    fireEvent.input(field("Poll every"), "0");
    expect(screen.getByText("Enter 1 or more.")).toBeInTheDocument();
    expect(field("Poll every")).toHaveAttribute("aria-invalid", "true");
    expect(save()).toBeDisabled();
    fireEvent.input(field("Poll every"), "");
    expect(screen.getByText("Enter a value. To leave it out, delete its line in config.toml.")).toBeInTheDocument();
    fireEvent.input(field("Poll every"), "7.5");
    expect(screen.getByText("Enter a whole number.")).toBeInTheDocument();
    fireEvent.input(field("Poll every"), "20");

    fireEvent.input(field("End"), "9:30");
    expect(screen.getByText("Enter a time after the start.")).toBeInTheDocument();
    fireEvent.input(field("End"), "6pm");
    expect(screen.getByText("Enter a 24-hour time such as 18:00.")).toBeInTheDocument();
    fireEvent.input(field("End"), "18:30");

    for (const day of ["Mon", "Tue", "Wed", "Thu", "Fri"]) fireEvent.click(field(day));
    expect(screen.getByText("Choose at least one day.")).toBeInTheDocument();
    expect(save()).toBeDisabled();
    fireEvent.click(field("Sat"));
    expect(screen.queryByText("Choose at least one day.")).not.toBeInTheDocument();
    expect(save()).toBeEnabled();
    expect(host.calls("save-settings")).toEqual([]);
  });

  it("refuses an answer limit of 0 or less inline, in whooper-settings set's words, and saves one above 0", async () => {
    // schemas/settings.json gives [ask] timeout_minutes exclusiveMinimum 0, which whooper-settings set
    // refuses 0 by with "settings.ask.timeout_minutes is not above 0".
    const host = await openSettings();
    for (const value of ["0", "-1"]) {
      fireEvent.input(field("Stop an answer after"), value);
      expect(screen.getByText("Enter a number above 0.")).toBeInTheDocument();
      expect(field("Stop an answer after")).toHaveAttribute("aria-invalid", "true");
      expect(save()).toBeDisabled();
    }
    fireEvent.input(field("Stop an answer after"), "0.5");
    expect(screen.queryByText("Enter a number above 0.")).not.toBeInTheDocument();
    expect(host.calls("save-settings")).toEqual([]);
    fireEvent.click(save());
    await screen.findByText(/^Saved\./);
    expect(host.calls("save-settings")).toEqual([[JSON.stringify({ ask: { timeout_minutes: 0.5 } })]]);
  });

  it("words each bound a number setting may have as whooper-settings set refuses it", () => {
    expect(boundsProblem(0, { minimum: 1 })).toBe("Enter 1 or more.");
    expect(boundsProblem(0, { exclusiveMinimum: 0 })).toBe("Enter a number above 0.");
    // The schema sets no maximum yet.
    expect(boundsProblem(61, { maximum: 60 })).toBe("Enter 60 or less.");
    expect(boundsProblem(60, { exclusiveMaximum: 60 })).toBe("Enter a number below 60.");
    expect(boundsProblem(1, { minimum: 1, exclusiveMinimum: 0, maximum: 1, exclusiveMaximum: 2 })).toBeNull();
  });

  it("saves only the changed settings with save-settings, reads them again, and says when they apply", async () => {
    const host = await openSettings();
    fireEvent.input(field("Poll every"), "30");
    fireEvent.change(field("AI"), { target: { value: "Codex CLI" } });
    fireEvent.change(field("Ask", "Advanced"), { target: { value: "Claude Code" } });
    fireEvent.input(field("Review skills"), "code-review\nsecurity\n");
    fireEvent.click(save());
    const note = await screen.findByText(/^Saved\./);
    expect(host.calls("save-settings")).toEqual([
      [JSON.stringify({ ai: { use: "Codex CLI", advanced: { ask: "Claude Code" } }, schedule: { interval_minutes: 30 }, review: { skills: ["code-review", "security"] } })],
    ]);
    expect(note.textContent).toMatch(
      /^Saved\. The round already set for .+ still starts then; the new schedule times the rounds after it\. Each poll and review that starts from now on uses the new settings; one already running keeps the old ones\. Each review, question, poll, and rewrite that starts from now on runs on the AI you chose; one already running keeps its AI\.$/,
    );
    expect(host.calls("get-settings")).toEqual([[], []]);
    expect(field("Poll every")).toHaveValue(30);
    expect(field("AI")).toHaveValue("Codex CLI");
    expect(field("Ask", "Advanced")).toHaveValue("Claude Code");
    expect(save()).toBeDisabled();
  });

  it("keeps each choice shown as edits redraw its options, and drops Not set once a choice is made", async () => {
    const settings = fixtures.settings();
    settings.ai = { use: "Devin", advanced: { review: "Codex CLI" } };
    await openSettings(settings);
    const options = (name: string) => [...field(name, "Advanced").querySelectorAll("option")].map((option) => option.textContent);
    expect(field("Reviews", "Advanced")).toHaveValue("Codex CLI");
    expect(field("Slack poll", "Advanced")).toHaveValue("");
    expect(options("Slack poll")).toEqual(["Not set", "Same as above", "Claude Code", "Devin", "Codex CLI"]);
    fireEvent.input(field("Poll every"), "30");
    expect(field("Reviews", "Advanced")).toHaveValue("Codex CLI");
    expect(field("Slack poll", "Advanced")).toHaveValue("");
    fireEvent.change(field("Slack poll", "Advanced"), { target: { value: "Devin" } });
    expect(options("Slack poll")).toEqual(["Same as above", "Claude Code", "Devin", "Codex CLI"]);
    expect(field("Slack poll", "Advanced")).toHaveValue("Devin");
    expect(field("Reviews", "Advanced")).toHaveValue("Codex CLI");
  });

  it("takes 1 to 8 reviews at once on this Mac, and saves only that change", async () => {
    const host = await openSettings();
    for (const [value, problem] of [["0", "Enter 1 or more."], ["9", "Enter 8 or less."], ["2.5", "Enter a whole number."]]) {
      fireEvent.input(field("Reviews at once on this Mac"), value);
      expect(screen.getByText(problem)).toBeInTheDocument();
      expect(save()).toBeDisabled();
    }
    fireEvent.input(field("Reviews at once on this Mac"), "5");
    fireEvent.click(save());
    await waitFor(() => expect(host.calls("save-settings")).toEqual([[JSON.stringify({ review: { local_parallel: 5 } })]]));
    expect(await screen.findByText("Saved. The next round on this Mac runs up to 5 reviews at once; a round already running keeps its number.")).toBeInTheDocument();
  });

  it("takes 1 to 32 reviews at once on a provider", async () => {
    const host = await openSettings();
    fireEvent.input(field("Reviews at once on a provider"), "33");
    expect(screen.getByText("Enter 32 or less.")).toBeInTheDocument();
    fireEvent.input(field("Reviews at once on a provider"), "12");
    fireEvent.click(save());
    await waitFor(() => expect(host.calls("save-settings")).toEqual([[JSON.stringify({ review: { provider_parallel: 12 } })]]));
    expect(await screen.findByText("Saved. The next round on a provider runs up to 12 reviews at once; a round already running keeps its number.")).toBeInTheDocument();
  });

  it("reverts unsaved changes", async () => {
    await openSettings();
    fireEvent.input(field("Stop an answer after"), "3");
    fireEvent.click(screen.getByRole("button", { name: "Revert" }));
    expect(field("Stop an answer after")).toHaveValue(10);
    expect(save()).toBeDisabled();
  });

  it("searching shows only matching settings with a count", async () => {
    await openSettings();
    search("timeout");
    const input = field("Stop a review after");
    search("review timeout");
    // The same input, not a new one: a narrower search keeps the fields it still shows drawn.
    expect(field("Stop a review after")).toBe(input);
    // [ask] timeout_minutes matches too: its description says it answers a question about a review.
    expect(field("Stop an answer after")).toBeInTheDocument();
    expect(screen.queryByRole("group", { name: "Days" })).not.toBeInTheDocument();
    expect(screen.queryByLabelText("Poll every")).not.toBeInTheDocument();
    expect(screen.getByText(`2 of ${TOTAL} settings`)).toBeInTheDocument();
    expect([...screen.getByRole("group", { name: "Review runs" }).querySelectorAll("legend mark")].map((mark) => mark.textContent)).toEqual(["Review"]);
  });

  it("marks the search's words in a text field's label and hint", async () => {
    await openSettings();
    search("script");
    const input = field("Notification script");
    const marks = (selector: string) => [...input.closest(".pt-field")!.querySelectorAll(`${selector} mark`)].map((mark) => mark.textContent);
    expect(marks(".pt-field-label")).toEqual(["script"]);
    expect(marks(".pt-field-hint")).toEqual(["script", "script"]);
    // The marks are drawn in the label and hint, so the control's name and description stay their text.
    expect(input).toHaveAccessibleName("Notification script");
    expect(input).toHaveAccessibleDescription(/^A script whooper-round runs as <script> <title> <message>/);
  });

  it("marks the search's words in number and select fields' labels", async () => {
    await openSettings();
    search("review");
    const labelMarks = (input: HTMLElement) => [...input.closest(".pt-field")!.querySelectorAll(".pt-field-label mark")].map((mark) => mark.textContent);
    expect(labelMarks(field("Stop a review after"))).toEqual(["review"]);
    expect(labelMarks(field("What a review may do", "Devin"))).toEqual(["review"]);
  });

  it("an edit hidden by the search is still saved", async () => {
    const host = await openSettings();
    search("timeout");
    fireEvent.input(field("Stop a review after"), "50");
    expect(screen.queryByText(/hidden by the search/)).not.toBeInTheDocument();
    search("days");
    expect(screen.queryByLabelText("Stop a review after")).not.toBeInTheDocument();
    expect(screen.getByText("1 changed setting is hidden by the search.")).toBeInTheDocument();
    // Enter in the box doesn't press Save.
    expect(dom.keyDown(screen.getByRole("searchbox", { name: "Search settings" }), { key: "Enter" })).toBe(false);
    expect(host.calls("save-settings")).toEqual([]);
    fireEvent.click(save());
    await screen.findByText(/^Saved\./);
    expect(host.calls("save-settings")).toEqual([[JSON.stringify({ review: { timeout_minutes: 50 } })]]);
  });

  it("a refused field the search hides shows its reason and Show reveals it", async () => {
    await openSettings();
    search("timeout");
    fireEvent.input(field("Stop a review after"), "2.5");
    search("days");
    expect(save()).toBeDisabled();
    expect(screen.getByText("Stop a review after: Enter a whole number.")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Show" }));
    expect(screen.getByRole("searchbox", { name: "Search settings" })).toHaveValue("");
    expect(field("Stop a review after")).toHaveFocus();
    expect(screen.queryByRole("button", { name: "Show" })).not.toBeInTheDocument();
  });

  it("Show focuses the first day when no day is chosen", async () => {
    await openSettings();
    for (const day of ["Mon", "Tue", "Wed", "Thu", "Fri"]) fireEvent.click(field(day));
    search("timeout");
    expect(screen.getByText("Days: Choose at least one day.")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Show" }));
    expect(field("Mon")).toHaveFocus();
  });

  it("no match offers Clear", async () => {
    await openSettings();
    search("zzz");
    expect(screen.getByText(/^No settings match “zzz”\.\s*$/)).toBeInTheDocument();
    expect(screen.queryByLabelText("Poll every")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Clear" }));
    expect(screen.getByRole("searchbox", { name: "Search settings" })).toHaveValue("");
    expect(screen.queryByText(/No settings match/)).not.toBeInTheDocument();
    expect(screen.queryByText(/ of \d+ settings$/)).not.toBeInTheDocument();
    expect(field("Poll every")).toHaveValue(15);
    expect(screen.getByRole("group", { name: "Days" })).toBeInTheDocument();
    expect(field("Stop a review after")).toHaveValue(60);
  });

  it("words when each kind of change applies", () => {
    expect(appliesWhen({ ask: { timeout_minutes: 5 } }, null)).toBe("Saved. The next question you ask uses the new time limit.");
    expect(appliesWhen({ schedule: { start: "09:00" } }, null)).toBe("Saved. The new schedule times the next round whooper-run sets.");
    expect(appliesWhen({ review: { timeout_minutes: 30, local_parallel: 2 } }, null)).toBe(
      "Saved. Each poll and review that starts from now on uses the new settings; one already running keeps the old ones. The next round on this Mac runs up to 2 reviews at once; a round already running keeps its number.",
    );
  });
});
