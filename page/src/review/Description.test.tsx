import { screen, waitFor, within } from "@testing-library/dom";
import { afterEach, describe, expect, it } from "vitest";
import { fakeImage, MEDIA_DESCRIPTION, MEDIA_DESCRIPTION_HTML, mediaDescriptionImages, RETRY_RUN } from "../fixtures";
import { setPanelTab } from "./Ask";
import { resolveHref } from "./Description";
import { fireEvent, openReview, SLOW, walkthrough } from "../test/review";
import type { FakeHostOptions } from "../fakeHost";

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

describe("the PR's description as GitHub draws it", () => {
  it("shows each image from the copy Whooper saved, and says which it couldn't load with a link to the PR", async () => {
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
    // A path in the repo opens at the PR's head as Whooper last read it.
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
      refuse: (action, args) => (action === "show-review" && args.includes("--image") && args.at(-1) === "1" ? "whooper-show: the review's description has no saved image 1" : null),
    });
    await within(description).findByRole("img", { name: "CI" });
    await waitFor(() => expect(description.querySelectorAll(".desc-not-shown")).toHaveLength(2));
    expect(description.querySelector(".desc-not-shown")).toHaveAttribute("title", "Upload retries: whooper-show: the review's description has no saved image 1");
  });

  it("opens the walkthrough with the same description and images", async () => {
    openReview(RETRY_RUN, MEDIA);
    await walkthrough();
    const top = document.querySelector<HTMLElement>(".walk-description")!;
    expect(await within(top).findByRole("img", { name: "Upload retries" })).toHaveAttribute("src", fakeImage(1));
    expect(within(top).getByRole("heading", { name: "Why" })).toBeInTheDocument();
  });
});

describe("a description Whooper saved no HTML for", () => {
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
});
