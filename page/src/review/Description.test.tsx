import { fireEvent as dom, screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";
import { fakeImage, MEDIA_DESCRIPTION, MEDIA_DESCRIPTION_HTML, mediaDescriptionImages, RETRY_RUN } from "../fixtures";
import { setPanelTab } from "./Ask";
import { demoteHeadings, resolveHref } from "./Description";
import { fireEvent, openReview, SLOW, walkthrough } from "../test/review";
import { FAKE_STATE, type FakeHostOptions } from "../fakeHost";

const rail = () => screen.findByRole("button", { name: "Ask · PR · A" }, SLOW);
const prPanel = () => screen.getByRole("complementary", { name: "PR details" });
const MEDIA = { description: MEDIA_DESCRIPTION, description_html: MEDIA_DESCRIPTION_HTML, description_images: mediaDescriptionImages() };

/** Opens the retry review, with shown's description, on its Ask panel's PR tab, and returns the tab's Description. */
async function openDescription(shown: object = MEDIA, options: FakeHostOptions = {}) {
  const host = openReview(RETRY_RUN, shown, options);
  fireEvent.click(await rail());
  fireEvent.click(screen.getByRole("tab", { name: "PR" }));
  return { host, description: within(prPanel()).getByRole("region", { name: "Description" }) };
}

afterEach(() => {
  setPanelTab("ask");
  vi.useRealTimers();
});

describe("resolveHref", () => {
  it("reads a path in the description as a file of the repo at the PR's head", () => {
    expect(resolveHref("docs/a.md", "o/r", "abc")).toBe("https://github.com/o/r/blob/abc/docs/a.md");
    expect(resolveHref("/docs/a.md#L3", "o/r", "abc")).toBe("https://github.com/o/r/blob/abc/docs/a.md#L3");
    expect(resolveHref("./a.md", "o/r", null)).toBe("https://github.com/o/r/blob/HEAD/a.md");
    expect(resolveHref("//github.com/o/r/pull/2", "o/r", "abc")).toBe("https://github.com/o/r/pull/2");
    expect(resolveHref("https://example.com/x", "o/r", "abc")).toBe("https://example.com/x");
    expect(resolveHref("#user-content-fn-1", "o/r", "abc")).toBe("#user-content-fn-1");
    expect(resolveHref("mailto:sam@example.com", "o/r", "abc")).toBe("mailto:sam@example.com");
    expect(resolveHref("  ", "o/r", "abc")).toBeNull();
    expect(resolveHref("https://", "o/r", "abc")).toBeNull();
  });
});

describe("demoteHeadings", () => {
  it("puts each heading three levels down, h3 and below at h6, and leaves fenced code as it is", () => {
    const text = ["# Title", "## Why", "### How", "#### Notes", "####### seven", "#hashtag", "> ## Quoted", "```md", "# not a heading", "```", "~~~", "## nor this", "~~~"].join("\n");
    expect(demoteHeadings(text)).toBe(["#### Title", "##### Why", "###### How", "###### Notes", "####### seven", "#hashtag", "> ##### Quoted", "```md", "# not a heading", "```", "~~~", "## nor this", "~~~"].join("\n"));
  });

  it("writes a setext heading as an ATX heading on one line, and leaves a thematic break or a list's dashes", () => {
    const text = ["Big title", "===", "", "Two lines", "of title", "---", "", "#hashtag", "===", "", "---", "", "- item", "---", "", "    code", "---"].join("\n");
    expect(demoteHeadings(text)).toBe(["#### Big title", "", "##### Two lines of title", "", "#### #hashtag", "", "---", "", "- item", "---", "", "    code", "---"].join("\n"));
  });

  it("leaves a list item's wrapped line above a thematic break, and a # line in a quoted code block, and demotes headings in lists and quotes", () => {
    const text = ["- Step one", "  wraps here", "---", "", "> ```sh", "> # install deps", "> ```", "", "- # In a list", "", "> Quoted", "> title", "> ---"].join("\n");
    expect(demoteHeadings(text)).toBe(["- Step one", "  wraps here", "---", "", "> ```sh", "> # install deps", "> ```", "", "- #### In a list", "", "> ##### Quoted title"].join("\n"));
  });
});

describe("the PR's description as GitHub draws it", () => {
  it("shows each image from the copy Wooper saved, and says which it couldn't load with a link to the PR", async () => {
    const { host, description } = await openDescription();
    const badge = await within(description).findByRole("img", { name: "CI" });
    expect(badge).toHaveAttribute("src", fakeImage(0));
    const shot = await within(description).findByRole("img", { name: "Upload retries" });
    expect(shot).toHaveAttribute("src", fakeImage(1));
    expect(shot).toHaveAttribute("width", "640");
    // GitHub's link from a screenshot to itself goes; the badge keeps its link to GitHub.
    expect(shot.closest("a")).toBeNull();
    expect(badge.closest("a")).toHaveAttribute("href", "https://github.com/example-org/widgets/actions");

    const lost = description.querySelector(".desc-not-shown")!;
    expect(lost).toHaveTextContent("Image not loaded · Open on GitHub");
    expect(lost).toHaveAttribute("title", "Old chart: GitHub answered HTTP 404");
    fireEvent.click(within(lost as HTMLElement).getByRole("link", { name: "Open on GitHub" }));
    await waitFor(() => expect(host.opened).toEqual(["https://github.com/example-org/widgets/pull/131"]));

    // Show raw still shows the Markdown as written.
    fireEvent.click(within(description).getByRole("button", { name: "Show raw" }));
    expect(within(description).getByLabelText("Description as written").textContent).toBe(MEDIA_DESCRIPTION);
  });

  it("opens GitHub links and repo paths through Prompting Time, and offers another site's link to copy", async () => {
    const { host, description } = await openDescription();
    fireEvent.click(within(description).getByRole("link", { name: "#118" }));
    await waitFor(() => expect(host.opened).toEqual(["https://github.com/example-org/widgets/issues/118"]));
    // A path in the repo opens at the PR's head as Wooper last read it.
    fireEvent.click(within(description).getByRole("link", { name: "the retry notes" }));
    await waitFor(() => expect(host.opened.at(-1)).toBe("https://github.com/example-org/widgets/blob/cccc2222dddd/docs/retries.md"));

    const outage = within(description).getByRole("link", { name: "the outage report" });
    expect(outage).toHaveAttribute("title", "https://status.example.com/incidents/42");
    expect(outage).toHaveAttribute("aria-expanded", "false");
    fireEvent.click(outage);
    expect(outage).toHaveAttribute("aria-expanded", "true");
    const note = description.querySelector(".desc-link-note") as HTMLElement;
    expect(note).toHaveTextContent("Prompting Time opens only GitHub links. https://status.example.com/incidents/42");
    expect(within(note).getByRole("button", { name: "Copy link" })).toBeInTheDocument();
    expect(host.opened).toHaveLength(2);
    fireEvent.click(outage);
    expect(description.querySelector(".desc-link-note")).toBeNull();
  });

  it("keeps none of the HTML's scripts, event handlers, or javascript: links, and shows task lists' boxes disabled", async () => {
    const { description } = await openDescription();
    await within(description).findByRole("img", { name: "CI" });
    expect(description.querySelector("script")).toBeNull();
    expect((window as { hacked?: boolean }).hacked).toBeUndefined();
    expect(description.textContent).not.toContain("window.hacked");
    expect(description.querySelector("[onclick]")).toBeNull();
    expect(description.querySelector("[style]")).toBeNull();
    expect(description.querySelector("[class*='issue-link']")).toBeNull();
    expect(within(description).queryByRole("link", { name: "here" })).toBeNull();
    expect(description).toHaveTextContent("Docs here");
    const boxes = within(description).getAllByRole("checkbox");
    expect(boxes.map((box) => [(box as HTMLInputElement).checked, (box as HTMLInputElement).disabled])).toEqual([
      [true, true],
      [false, true],
    ]);
  });

  it("says why an image it couldn't read isn't shown", async () => {
    const { description } = await openDescription(MEDIA, {
      refuse: (action, args) => (action === "show-review" && args.includes("--image") && args.at(-1) === "1" ? "wooper-show: the review's description has no saved image 1" : null),
    });
    await within(description).findByRole("img", { name: "CI" });
    await waitFor(() => expect(description.querySelectorAll(".desc-not-shown")).toHaveLength(2));
    expect(description.querySelector(".desc-not-shown")).toHaveAttribute("title", "Upload retries: wooper-show: the review's description has no saved image 1");
  });

  it("opens the walkthrough with the same description and images", async () => {
    openReview(RETRY_RUN, MEDIA);
    await walkthrough();
    const top = document.querySelector<HTMLElement>(".walk-description")!;
    expect(await within(top).findByRole("img", { name: "Upload retries" })).toHaveAttribute("src", fakeImage(1));
    // The description's h2 sits under the walkthrough's h3 "Description", as an h5.
    expect(within(top).getByRole("heading", { name: "Why" })).toHaveProperty("tagName", "H5");
  });

  it("draws the description's own headings below the PR tab's h3 Description", async () => {
    const html = "<h1>Summary</h1><h2>Why</h2><h3>How</h3><h6>Aside</h6><p>Text.</p>";
    const { description } = await openDescription({ description: "# Summary", description_html: html, description_images: [] });
    await within(description).findByText("Text.");
    expect(within(description).getByRole("heading", { name: "Description" })).toHaveProperty("tagName", "H3");
    const levels = ["Summary", "Why", "How", "Aside"].map((name) => within(description).getByRole("heading", { name }).tagName);
    expect(levels).toEqual(["H4", "H5", "H6", "H6"]);
  });
});

describe("a description Wooper saved no HTML for", () => {
  it("shows the Markdown, whose GitHub links open through Prompting Time and whose other links offer their address to copy", async () => {
    const text = "See [#7](https://github.com/example-org/widgets/pull/7) and [the docs](https://docs.example.com/retry).\n\n![chart](https://github.com/user-attachments/assets/1)";
    const { host, description } = await openDescription({ description: text });
    expect(description).toHaveTextContent("[Image: chart]");
    fireEvent.click(within(description).getByRole("link", { name: "#7" }));
    await waitFor(() => expect(host.opened).toEqual(["https://github.com/example-org/widgets/pull/7"]));
    fireEvent.click(within(description).getByRole("link", { name: "the docs" }));
    expect(description.querySelector(".desc-link-note")).toHaveTextContent("Prompting Time opens only GitHub links. https://docs.example.com/retry");
    expect(host.opened).toHaveLength(1);
  });

  it("draws the Markdown's headings below the PR tab's h3 Description", async () => {
    const text = "# Summary\n\n## Why\n\nText.\n\nHow\n---";
    const { description } = await openDescription({ description: text });
    expect(within(description).getByRole("heading", { name: "Description" })).toHaveProperty("tagName", "H3");
    const levels = () => ["Summary", "Why", "How"].map((name) => within(description).getByRole("heading", { name }).tagName);
    await waitFor(() => expect(levels()).toEqual(["H4", "H5", "H5"]));
    expect(within(description).queryByRole("heading", { level: 1 })).toBeNull();
    expect(within(description).queryByRole("heading", { level: 2 })).toBeNull();
  });
});

describe("the image viewer", () => {
  const viewer = () => screen.getByRole("dialog");
  const scale = () => viewer().querySelector(".viewer-scale")!.textContent;
  const shownImage = () => viewer().querySelector<HTMLImageElement>(".viewer-image")!;
  const command = (key: string) => fireEvent.keyDown(viewer(), { key, metaKey: true });
  const key = (key: string) => fireEvent.keyDown(viewer(), { key });
  const button = (name: string) => within(viewer()).getByRole("button", { name });

  /** Opens the retry review's walkthrough with the media description and the viewer on its screenshot. */
  async function openViewer(options: FakeHostOptions = {}) {
    const host = openReview(RETRY_RUN, MEDIA, options);
    await walkthrough();
    const top = document.querySelector<HTMLElement>(".walk-description")!;
    const opener = await within(top).findByRole("button", { name: "Show Upload retries larger" });
    opener.focus();
    fireEvent.click(opener);
    await waitFor(() => expect(shownImage()).toHaveAttribute("src", fakeImage(1)));
    return { host, top, opener };
  }

  /** Gives the viewer's stage 800 x 600 and its image 1600 x 900, which jsdom lays out as 0 x 0. */
  function lay() {
    const stage = viewer().querySelector<HTMLElement>(".viewer-stage")!;
    Object.defineProperties(stage, { clientWidth: { value: 800 }, clientHeight: { value: 600 } });
    stage.getBoundingClientRect = () => ({ left: 0, top: 0, width: 800, height: 600, right: 800, bottom: 600, x: 0, y: 0, toJSON: () => ({}) });
    Object.defineProperties(shownImage(), { naturalWidth: { value: 1600 }, naturalHeight: { value: 900 } });
    return stage;
  }

  it("shows a screenshot larger on a click, and closes on Esc or a click outside it, giving the focus back", async () => {
    const { top, opener } = await openViewer();
    expect(viewer()).toHaveAccessibleName("Upload retries");
    expect(viewer()).toHaveAttribute("aria-modal", "true");
    expect(viewer()).toHaveTextContent("Upload retries · 2 of 2");
    expect(document.activeElement).toBe(viewer());
    // The badge's link to GitHub keeps its click, so the badge opens no viewer.
    expect(within(top).queryByRole("button", { name: "Show CI larger" })).toBeNull();

    // The walkthrough's j and k wait while the viewer is open.
    key("Escape");
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(document.activeElement).toBe(opener);

    fireEvent.click(opener);
    await waitFor(() => expect(shownImage()).toBeInTheDocument());
    // A click on the image keeps it open; one on the dark part around it closes it.
    fireEvent.click(shownImage());
    expect(viewer()).toBeInTheDocument();
    fireEvent.click(viewer().querySelector(".viewer-stage")!);
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(document.activeElement).toBe(opener);

    fireEvent.click(opener);
    await waitFor(() => expect(shownImage()).toBeInTheDocument());
    fireEvent.click(button("Close"));
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("zooms with ⌘+, ⌘−, and the buttons, and fits again with ⌘0 or Fit", async () => {
    await openViewer();
    expect(scale()).toBe("100%");
    expect(button("Fit")).toBeDisabled();
    command("=");
    expect(scale()).toBe("125%");
    fireEvent.click(button("Zoom in"));
    expect(scale()).toBe("156%");
    command("-");
    expect(scale()).toBe("125%");
    fireEvent.click(button("Zoom out"));
    expect(scale()).toBe("100%");
    command("+");
    expect(button("Fit")).toBeEnabled();
    command("0");
    expect(scale()).toBe("100%");
    command("=");
    fireEvent.click(button("Fit"));
    expect(scale()).toBe("100%");
  });

  it("moves a zoomed image by dragging or with the arrows, no further than its edges, and switches fit and its own size on a double-click", async () => {
    await openViewer();
    const stage = lay();
    const transform = () => shownImage().style.transform;
    command("0");
    expect(scale()).toBe("50%");
    // At fit the image can't move.
    dom.pointerDown(shownImage(), { button: 0, clientX: 400, clientY: 300 });
    dom.pointerMove(stage, { clientX: 300, clientY: 250 });
    dom.pointerUp(stage);
    flush();
    expect(transform()).toBe("translate(-50%, -50%) translate(0px, 0px) scale(0.5)");

    dom.dblClick(shownImage(), { clientX: 400, clientY: 300 });
    flush();
    expect(scale()).toBe("100%");
    dom.pointerDown(shownImage(), { button: 0, clientX: 400, clientY: 300 });
    dom.pointerMove(stage, { clientX: 300, clientY: 250 });
    dom.pointerUp(stage);
    flush();
    expect(transform()).toBe("translate(-50%, -50%) translate(-100px, -50px) scale(1)");
    // A drag past the image's edge stops where its edge meets the stage's: 400 px across, 150 down.
    dom.pointerDown(shownImage(), { button: 0, clientX: 400, clientY: 300 });
    dom.pointerMove(stage, { clientX: -2000, clientY: -2000 });
    dom.pointerUp(stage);
    flush();
    expect(transform()).toBe("translate(-50%, -50%) translate(-400px, -150px) scale(1)");
    // A click that ends a drag closes nothing.
    fireEvent.click(stage);
    expect(viewer()).toBeInTheDocument();
    // ← moves the image a tenth of the stage to the right, toward its left edge.
    key("ArrowLeft");
    expect(transform()).toBe("translate(-50%, -50%) translate(-320px, -150px) scale(1)");

    dom.dblClick(shownImage(), { clientX: 400, clientY: 300 });
    flush();
    expect(transform()).toBe("translate(-50%, -50%) translate(0px, 0px) scale(0.5)");
  });

  it("shows the description's other saved images with j and k, in its order, stopping at either end", async () => {
    await openViewer();
    key("k");
    await waitFor(() => expect(shownImage()).toHaveAttribute("src", fakeImage(0)));
    expect(viewer()).toHaveAccessibleName("CI");
    expect(viewer()).toHaveTextContent("CI · 1 of 2");
    // An SVG, which Prompting Time does not open in Preview.
    expect(within(viewer()).queryByRole("button", { name: "Open in Preview" })).toBeNull();
    key("k");
    expect(viewer()).toHaveTextContent("1 of 2");
    key("j");
    await waitFor(() => expect(shownImage()).toHaveAttribute("src", fakeImage(1)));
    expect(viewer()).toHaveTextContent("Upload retries · 2 of 2");
    key("j");
    expect(viewer()).toHaveTextContent("2 of 2");
  });

  it("asks Prompting Time to open the saved file in Preview, and opens the PR on GitHub", async () => {
    const { host } = await openViewer();
    fireEvent.click(button("Open in Preview"));
    await waitFor(() => expect(host.openedFiles).toEqual([`${FAKE_STATE}/runs/${RETRY_RUN}/description/2.png`]));
    await waitFor(() => expect(viewer().querySelector(".feedback, .w-feedback")).toBeNull());
    fireEvent.click(button("Open on GitHub"));
    await waitFor(() => expect(host.opened).toEqual(["https://github.com/example-org/widgets/pull/131"]));
  });

  it("keeps Tab among its buttons", async () => {
    await openViewer();
    const controls = within(viewer()).getAllByRole("button");
    controls.at(-1)!.focus();
    fireEvent.keyDown(controls.at(-1)!, { key: "Tab" });
    expect(document.activeElement).toBe(controls[0]);
    fireEvent.keyDown(controls[0], { key: "Tab", shiftKey: true });
    expect(document.activeElement).toBe(controls.at(-1));
  });
});
