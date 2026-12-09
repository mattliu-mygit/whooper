import { fireEvent as dom, screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { describe, expect, it, vi } from "vitest";
import type { Submitted } from "./protocol";
import type { FakeHostOptions } from "./fakeHost";
import { renderWithFakeHost } from "./test/connect";

// A review whose submit posted an approval with a message, opened in the Diff view.
const RUN = "20310727T010246Z-101";
const URL = "https://github.com/example-org/widgets/pull/101#pullrequestreview-7001";

const fireEvent = {
  click: (element: Element) => (dom.click(element), flush()),
  input: (element: Element, init: object) => (dom.input(element, init), flush()),
  keyDown: (element: Element, init: object) => (dom.keyDown(element, init), flush()),
};
const SLOW = { timeout: 15_000 };

const posted = (body: string, event: "APPROVE" | "COMMENT" = "APPROVE"): Submitted => ({
  status: "posted",
  request: { event, body },
  response: { id: 7001, html_url: URL },
});

function open(body: string, options: FakeHostOptions = {}) {
  return renderWithFakeHost({ openOnReady: `/reviews/${RUN}`, shown: { [RUN]: { submitted: posted(body) } }, ...options });
}

const region = () => screen.findByRole("region", { name: "Your review on GitHub" }, SLOW);
const editor = () => screen.findByRole("textbox", { name: "Review message on GitHub" }, SLOW);
/** The request Prompting Time's confirmation showed for the nth edit. */
const confirmed = (confirmEdit: ReturnType<typeof vi.fn>, n = 0) => JSON.parse(confirmEdit.mock.calls[n][0] as string);
// After an action, the page holds its buttons for HOLD_MS.
const enabled = (find: () => HTMLElement) =>
  waitFor(
    () => {
      const button = find();
      expect(button).toBeEnabled();
      return button;
    },
    { timeout: 2_000 },
  );

describe("the posted review's message", () => {
  it("shows the message in place of the submit controls, reads GitHub's copy into the editor, and saves it after the confirmation", async () => {
    const confirmEdit = vi.fn().mockResolvedValue(true);
    const host = open("Looks good.", { confirmEdit });
    const section = await region();
    expect(section).toHaveTextContent("Your review on GitHub · Approved");
    expect(section).toHaveTextContent("Looks good.");
    expect(section).not.toHaveTextContent("edited");
    const bar = screen.getByRole("region", { name: "Submit review" });
    expect(within(bar).queryByRole("button", { name: "Submit review" })).not.toBeInTheDocument();
    expect(within(bar).queryByRole("textbox", { name: "Review message" })).not.toBeInTheDocument();

    fireEvent.click(await enabled(() => within(section).getByRole("button", { name: "Edit message" })));
    const box = await editor();
    expect(host.calls("review-message")).toEqual([[RUN]]);
    expect(box).toHaveValue("Looks good.");
    expect(within(section).queryByText(/Changed on GitHub/)).not.toBeInTheDocument();
    // Nothing to save until the text differs from GitHub's.
    expect(within(section).getByRole("button", { name: "Save" })).toBeDisabled();

    fireEvent.input(box, { target: { value: "Looks good.\n\nAI comment (vetted)\n\nThe retry is safe." } });
    fireEvent.keyDown(box, { key: "Enter", metaKey: true });
    expect(await within(section).findByText("Saved on GitHub.")).toBeInTheDocument();
    // The page passes the text and GitHub's copy's digest; Prompting Time adds --print and --expect.
    expect(host.calls("edit-review-message")).toEqual([[RUN, "--was", "sha-of:Looks good.", "Looks good.\n\nAI comment (vetted)\n\nThe retry is safe."]]);
    expect(confirmed(confirmEdit)).toEqual({ review_id: 7001, url: URL, body: "Looks good.\n\nAI comment (vetted)\n\nThe retry is safe.", replaces: "Looks good." });
    // The review read again shows the new message, edited, and no editor.
    await waitFor(() => expect(section).toHaveTextContent(/edited (at|on) /));
    expect(section).toHaveTextContent("The retry is safe.");
    expect(screen.queryByRole("textbox", { name: "Review message on GitHub" })).not.toBeInTheDocument();
  }, 30_000);

  it("edits GitHub's version when the message changed there since Whooper posted it, and says so", async () => {
    const host = open("Looks good.");
    host.editOnGithub(RUN, "Looks good, after one fix on GitHub.");
    const section = await region();
    fireEvent.click(await enabled(() => within(section).getByRole("button", { name: "Edit message" })));
    expect(await editor()).toHaveValue("Looks good, after one fix on GitHub.");
    expect(within(section).getByRole("status")).toHaveTextContent("Changed on GitHub since Whooper posted it. This is GitHub's version.");
  }, 30_000);

  it("closes the editor on Esc or Cancel, and stays open with the text when the confirmation is cancelled", async () => {
    const confirmEdit = vi.fn().mockResolvedValue(false);
    const host = open("Looks good.", { confirmEdit });
    const section = await region();
    fireEvent.click(await enabled(() => within(section).getByRole("button", { name: "Edit message" })));
    fireEvent.input(await editor(), { target: { value: "Changed my mind." } });
    fireEvent.keyDown(await editor(), { key: "Escape" });
    expect(screen.queryByRole("textbox", { name: "Review message on GitHub" })).not.toBeInTheDocument();
    expect(section).toHaveTextContent("Looks good.");

    fireEvent.click(await enabled(() => within(section).getByRole("button", { name: "Edit message" })));
    await editor();
    fireEvent.click(within(section).getByRole("button", { name: "Cancel" }));
    expect(screen.queryByRole("textbox", { name: "Review message on GitHub" })).not.toBeInTheDocument();

    fireEvent.click(await enabled(() => within(section).getByRole("button", { name: "Edit message" })));
    fireEvent.input(await editor(), { target: { value: "New." } });
    fireEvent.click(within(section).getByRole("button", { name: "Save" }));
    await waitFor(() => expect(confirmEdit).toHaveBeenCalledOnce());
    await waitFor(() => expect(within(section).getByRole("button", { name: "Save" })).toHaveTextContent("Save"));
    expect(await editor()).toHaveValue("New.");
    expect(within(section).queryByRole("alert")).not.toBeInTheDocument();
    expect(host.calls("edit-review-message")).toHaveLength(1);
  }, 30_000);

  it("says Failed: and why when saving fails, and keeps the editor", async () => {
    const confirmEdit = vi.fn().mockResolvedValue(true);
    open("Looks good.", {
      confirmEdit,
      refuse: (action) => (action === "edit-review-message" ? "whooper review-message: saving the message on GitHub failed: Validation Failed (HTTP 422)" : null),
    });
    const section = await region();
    fireEvent.click(await enabled(() => within(section).getByRole("button", { name: "Edit message" })));
    fireEvent.input(await editor(), { target: { value: "New." } });
    fireEvent.click(within(section).getByRole("button", { name: "Save" }));
    expect(await within(section).findByRole("alert")).toHaveTextContent("Failed: whooper review-message: saving the message on GitHub failed: Validation Failed (HTTP 422)");
    expect(await editor()).toHaveValue("New.");
  }, 30_000);

  it("says Failed: and opens no editor when GitHub's copy can't be read, as for a dismissed review", async () => {
    open("Looks good.", {
      refuse: (action) => (action === "review-message" ? "whooper review-message: the review was dismissed on GitHub, so Whooper leaves its message as it is" : null),
    });
    const section = await region();
    fireEvent.click(await enabled(() => within(section).getByRole("button", { name: "Edit message" })));
    expect(await within(section).findByRole("alert")).toHaveTextContent("Failed: whooper review-message: the review was dismissed on GitHub");
    expect(screen.queryByRole("textbox", { name: "Review message on GitHub" })).not.toBeInTheDocument();
  }, 30_000);

  it("keeps the user's text and shows GitHub's new message when it changed there during the edit, then saves over it on the next Save", async () => {
    const confirmEdit = vi.fn().mockResolvedValue(true);
    const host = open("Looks good.", { confirmEdit });
    const section = await region();
    fireEvent.click(await enabled(() => within(section).getByRole("button", { name: "Edit message" })));
    fireEvent.input(await editor(), { target: { value: "Mine." } });
    host.editOnGithub(RUN, "Theirs, from GitHub.");
    fireEvent.click(within(section).getByRole("button", { name: "Save" }));
    expect(await within(section).findByText(/GitHub's message changed while you edited/)).toBeInTheDocument();
    expect(within(section).getByLabelText("GitHub's message now")).toHaveTextContent("Theirs, from GitHub.");
    expect(await editor()).toHaveValue("Mine.");
    expect(confirmEdit).not.toHaveBeenCalled();

    fireEvent.click(await enabled(() => within(section).getByRole("button", { name: "Save" })));
    expect(await within(section).findByText("Saved on GitHub.")).toBeInTheDocument();
    expect(host.calls("edit-review-message").at(-1)).toEqual([RUN, "--was", "sha-of:Theirs, from GitHub.", "Mine."]);
    expect(confirmed(confirmEdit).replaces).toBe("Theirs, from GitHub.");
  }, 30_000);

  it("offers Add a comment for a review posted without a message, says why, posts it on the PR after the confirmation, and shows it with a link", async () => {
    const confirmComment = vi.fn().mockResolvedValue(true);
    const host = open("", { confirmComment });
    const section = await region();
    expect(section).toHaveTextContent("No message.");
    expect(within(section).queryByRole("button", { name: "Edit message" })).not.toBeInTheDocument();
    expect(within(section).queryByRole("button", { name: "Add a message" })).not.toBeInTheDocument();
    fireEvent.click(await enabled(() => within(section).getByRole("button", { name: "Add a comment" })));
    // A comment needs no read of the review from GitHub.
    const box = await screen.findByRole("textbox", { name: "Comment on the PR" }, SLOW);
    expect(host.calls("review-message")).toEqual([]);
    expect(box).toHaveValue("");
    expect(within(section).getByRole("status")).toHaveTextContent("GitHub can't add a message to a review submitted without one, so this posts as a comment on the PR.");
    expect(within(section).getByRole("button", { name: "Post comment" })).toBeDisabled();

    const text = "Please see my reply here as well.\n\nAI comment (vetted)";
    fireEvent.input(box, { target: { value: text } });
    fireEvent.keyDown(box, { key: "Enter", metaKey: true });
    expect(await within(section).findByText("Posted on the PR.")).toBeInTheDocument();
    // The page passes the text as written; Prompting Time adds --print and --expect.
    expect(host.calls("comment-on-pr")).toEqual([[RUN, text]]);
    expect(host.calls("edit-review-message")).toEqual([]);
    expect(JSON.parse(confirmComment.mock.calls[0][0] as string)).toEqual({ repo: "example-org/widgets", pr: "101", body: text });
    const posted = await within(section).findByRole("group", { name: "Comment on the PR" });
    expect(posted).toHaveTextContent(/Comment on the PR · (at|on) .* · Open on GitHub/);
    expect(posted).toHaveTextContent("Please see my reply here as well.");
    fireEvent.click(within(posted).getByRole("link", { name: "Open on GitHub" }));
    await waitFor(() => expect(host.opened).toEqual(["https://github.com/example-org/widgets/pull/101#issuecomment-8800"]));
    expect(screen.queryByRole("textbox", { name: "Comment on the PR" })).not.toBeInTheDocument();
    expect(within(section).getByRole("button", { name: "Add a comment" })).toBeInTheDocument();
  }, 30_000);

  it("turns an edit into a comment when GitHub's copy of the review has no message", async () => {
    const confirmComment = vi.fn().mockResolvedValue(true);
    const host = open("Looks good.", { confirmComment });
    host.editOnGithub(RUN, "");
    const section = await region();
    fireEvent.click(await enabled(() => within(section).getByRole("button", { name: "Edit message" })));
    const box = await screen.findByRole("textbox", { name: "Comment on the PR" }, SLOW);
    expect(within(section).getByRole("status")).toHaveTextContent("The review has no message on GitHub now. GitHub can't add a message to a review submitted without one, so this posts as a comment on the PR.");
    fireEvent.input(box, { target: { value: "Still good." } });
    fireEvent.click(within(section).getByRole("button", { name: "Post comment" }));
    expect(await within(section).findByText("Posted on the PR.")).toBeInTheDocument();
    expect(host.calls("comment-on-pr")).toEqual([[RUN, "Still good."]]);
    expect(host.calls("edit-review-message")).toEqual([]);
  }, 30_000);

  it("keeps the user's text as a comment when GitHub's message went while they edited", async () => {
    const confirmEdit = vi.fn().mockResolvedValue(true);
    const host = open("Looks good.", { confirmEdit });
    const section = await region();
    fireEvent.click(await enabled(() => within(section).getByRole("button", { name: "Edit message" })));
    fireEvent.input(await editor(), { target: { value: "Mine." } });
    host.editOnGithub(RUN, "");
    fireEvent.click(within(section).getByRole("button", { name: "Save" }));
    expect(await screen.findByRole("textbox", { name: "Comment on the PR" }, SLOW)).toHaveValue("Mine.");
    expect(within(section).getByRole("status")).toHaveTextContent("The review's message was removed on GitHub while you edited.");
    expect(confirmEdit).not.toHaveBeenCalled();
  }, 30_000);

  it("won't save an empty message, and says why", async () => {
    const host = open("Looks good.");
    const section = await region();
    fireEvent.click(await enabled(() => within(section).getByRole("button", { name: "Edit message" })));
    const box = await editor();
    expect(within(section).queryByText(/can't be emptied/)).not.toBeInTheDocument();
    fireEvent.input(box, { target: { value: "  \n" } });
    expect(within(section).getByText("A message can't be emptied: GitHub can't add one back to a review left without one.")).toBeInTheDocument();
    expect(within(section).getByRole("button", { name: "Save" })).toBeDisabled();
    fireEvent.keyDown(box, { key: "Enter", metaKey: true });
    expect(host.calls("edit-review-message")).toEqual([]);
  }, 30_000);

  it("shows nothing to edit for a submit that posted only thread replies", async () => {
    renderWithFakeHost({ openOnReady: `/reviews/${RUN}`, shown: { [RUN]: { submitted: { status: "posted", request: { event: "COMMENT", body: "" }, response: null } } } });
    await screen.findByRole("region", { name: "Submit review" }, SLOW);
    expect(screen.queryByRole("region", { name: "Your review on GitHub" })).not.toBeInTheDocument();
  }, 30_000);
});
