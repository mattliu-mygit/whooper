import { createMemo, createSignal, onSettled, Show } from "solid-js";
import { CopyButton, Markdown, createFeedback, FeedbackLine } from "solid-ditto";
import { Dynamic, type JSX } from "@solidjs/web";
import manifest from "../../../prompting-time-plugin.json";
import type { DescriptionImage, SavedImage } from "../protocol";
import type { PageStore } from "../store";
import remarkGfm from "remark-gfm";
import remarkParse from "remark-parse";
import { unified } from "unified";
import { ImageViewer, type ViewerImage } from "./ImageViewer";

/** The origins Prompting Time opens links of: the manifest's page.open_urls, https://github.com. */
const OPEN_URLS: readonly string[] = manifest.page.open_urls;

/** Whether Prompting Time opens url: an https address of an origin the manifest lists. */
export function opens(url: string): boolean {
  try {
    const parsed = new URL(url);
    return parsed.protocol === "https:" && OPEN_URLS.includes(parsed.origin);
  } catch {
    return false;
  }
}

/**
 * Where a link of a PR's description goes: a fragment (#…) stays as it is; an address with a scheme,
 * or one starting with //, as https, is itself; any other is a path in the repo, which GitHub's own
 * pages read at the PR's head, so docs/a.md and /docs/a.md are
 * https://github.com/<repo>/blob/<head>/docs/a.md. null for an empty or broken address.
 */
export function resolveHref(href: string, repo: string, head: string | null): string | null {
  const text = href.trim();
  if (!text) return null;
  if (text.startsWith("#")) return text;
  try {
    if (/^[a-z][a-z0-9+.-]*:/i.test(text)) return new URL(text).href;
    if (text.startsWith("//")) return new URL(`https:${text}`).href;
    return new URL(text.replace(/^\/+/, ""), `https://github.com/${repo}/blob/${head ?? "HEAD"}/`).href;
  } catch {
    return null;
  }
}

/** The level a heading of the description takes: it sits under the h3 "Description", in the PR tab
 * and the walkthrough, so its own h1 becomes h4, its h2 h5, and h3 to h6 h6. */
const demoted = (level: number) => Math.min(6, level + 3);

/** The parser Ditto's Markdown component reads Markdown with, GitHub's extensions included, so the
 * headings demoteHeadings finds are the ones it draws. */
const markdownParser = unified().use(remarkParse).use(remarkGfm);

/** A node of the parsed Markdown, as much of it as demoteHeadings reads. */
interface MarkdownNode {
  type: string;
  depth?: number;
  children?: MarkdownNode[];
  position?: { start: { offset?: number }; end: { offset?: number } };
}

/**
 * The author's Markdown with each heading demoted as `demoted` says, for the Markdown component,
 * which draws a heading at its own level: `# Why` becomes `#### Why`, and a setext heading, a
 * paragraph underlined with `===` or `---`, becomes the same ATX heading on one line. It finds the
 * headings with the parser the component uses, so a line that only looks like one, such as `# x`
 * in a fenced code block or a list item's line above a thematic break, stays as it is.
 */
export function demoteHeadings(markdown: string): string {
  const headings: MarkdownNode[] = [];
  const walk = (node: MarkdownNode) => {
    if (node.type === "heading") headings.push(node);
    else node.children?.forEach(walk);
  };
  walk(markdownParser.parse(markdown) as MarkdownNode);
  let out = markdown;
  // From the last heading to the first, so each edit leaves the earlier offsets as they were.
  for (const heading of headings.reverse()) {
    const from = heading.position?.start.offset;
    const to = heading.position?.end.offset;
    if (from === undefined || to === undefined || !heading.depth) continue;
    const hashes = "#".repeat(demoted(heading.depth));
    // An ATX heading is one line: its hashes start it, after any indent.
    if (!out.slice(from, to).includes("\n")) {
      const at = from + (/^[ \t]*/.exec(out.slice(from, to))?.[0].length ?? 0);
      if (out.startsWith("#".repeat(heading.depth), at)) out = out.slice(0, at) + hashes + out.slice(at + heading.depth);
      continue;
    }
    // A setext heading: its text's lines, without the quote markers or indent that start each line
    // after the first, on one line, and no underline.
    const children = heading.children ?? [];
    const textFrom = children[0]?.position?.start.offset;
    const textTo = children.at(-1)?.position?.end.offset;
    if (textFrom === undefined || textTo === undefined) continue;
    const text = out
      .slice(textFrom, textTo)
      .split("\n")
      .map((line, index) => (index === 0 ? line : line.replace(/^[ \t]*(?:>[ \t]?)*[ \t]*/, "")).trim())
      .join(" ");
    out = `${out.slice(0, from)}${hashes} ${text}${out.slice(to)}`;
  }
  return out;
}

/** What drawing the description's HTML needs from the page: the review's PR, its saved images, and
 * how to open a GitHub address. */
interface Context {
  repo: string;
  head: string | null;
  prUrl: string;
  images: readonly DescriptionImage[];
  image(index: number): Promise<SavedImage>;
  open(url: string): void;
  /** Shows saved image `index` larger, in the viewer, which gives the focus back to `from` once it closes. */
  view(index: number, from: HTMLElement): void;
  /** Whether the node drawn is inside a link, whose click an image keeps. */
  inLink?: boolean;
  /** The element the description is drawn in, where a fragment link finds its target. */
  root(): HTMLElement | undefined;
}

/** Elements dropped with all they hold: they run code, load something, take input, or show nothing. */
const DROPPED = new Set(["script", "style", "svg", "math", "iframe", "frame", "frameset", "object", "embed", "template", "noscript", "form", "button", "textarea", "select", "option", "link", "meta", "base", "title", "head", "audio", "source", "track", "canvas", "map", "area", "dialog", "portal"]);

/** The elements drawn as themselves, each with the attributes it keeps; any other element not dropped
 * draws only what it holds, as GitHub's markdown-accessiblity-table and g-emoji do. */
const KEPT: Record<string, readonly string[]> = {
  p: [], br: [], hr: [], h1: [], h2: [], h3: [], h4: [], h5: [], h6: [],
  strong: [], b: [], em: [], i: [], del: [], s: [], ins: [], sub: [], sup: [], mark: [], small: [], u: [],
  code: [], pre: [], kbd: [], samp: [], var: [], tt: [], q: [], cite: [], abbr: ["title"],
  blockquote: [], ul: [], ol: ["start"], li: [], dl: [], dt: [], dd: [],
  table: [], thead: [], tbody: [], tfoot: [], tr: [], caption: [],
  th: ["align", "colspan", "rowspan"], td: ["align", "colspan", "rowspan"],
  details: ["open"], summary: [], div: [], span: [], figure: [], figcaption: [],
};

/** A size GitHub gives an image, kept only when it is a plain number of pixels. */
const pixels = (value: string | null) => (value && /^\d{1,5}$/.test(value) ? value : undefined);

/** The attributes of element that name keeps, with dir, which GitHub sets for right-to-left text. */
function keptAttributes(element: Element, name: string): Record<string, string> {
  const kept: Record<string, string> = {};
  for (const attribute of [...KEPT[name], "dir"]) {
    const value = element.getAttribute(attribute);
    if (value !== null) kept[attribute] = value;
  }
  return kept;
}

function drawNodes(nodes: NodeListOf<ChildNode> | ChildNode[], context: Context): JSX.Element[] {
  return [...nodes].map((node) => drawNode(node, context));
}

/** One node of GitHub's HTML as the page draws it: text as text, kept elements with their kept
 * attributes only, so no script, style, or event handler gets through, headings demoted under the
 * h3 "Description", and links and images as the page opens and shows them. */
function drawNode(node: ChildNode, context: Context): JSX.Element {
  if (node.nodeType === Node.TEXT_NODE) return node.textContent;
  if (node.nodeType !== Node.ELEMENT_NODE) return null;
  const element = node as Element;
  const name = element.localName;
  if (DROPPED.has(name)) return null;
  const children = () => drawNodes(element.childNodes, context);
  switch (name) {
    case "a": {
      // A link around its own image, as GitHub puts around every screenshot, draws only the image.
      const href = element.getAttribute("href") ?? "";
      const inner = href.startsWith("wooper-image:") ? context : { ...context, inLink: true };
      return <DescriptionLink href={href} anchor={element.getAttribute("id")} context={context}>{drawNodes(element.childNodes, inner)}</DescriptionLink>;
    }
    case "img":
      return <ImageView src={element.getAttribute("src") ?? ""} alt={element.getAttribute("alt") ?? ""} width={pixels(element.getAttribute("width"))} height={pixels(element.getAttribute("height"))} context={context} />;
    case "video":
      return <NotShown what="Video" context={context} />;
    case "input":
      // A task list's box, which GitHub draws disabled.
      return element.getAttribute("type") === "checkbox" ? <input type="checkbox" disabled checked={element.hasAttribute("checked")} /> : null;
    case "table":
      return (
        <div class="pt-markdown-table">
          <table>{children()}</table>
        </div>
      );
  }
  if (!(name in KEPT)) return <>{children()}</>;
  const heading = /^h([1-6])$/.exec(name);
  const drawnAs = heading ? `h${demoted(Number(heading[1]))}` : name;
  // GitHub names the targets of its footnote links user-content-…; the page keeps those names as
  // data-anchor, not id, so two drawings of one description name no element twice.
  const anchor = element.getAttribute("id");
  return (
    <Dynamic component={drawnAs} {...keptAttributes(element, name)} data-anchor={anchor?.startsWith("user-content-") ? anchor : undefined}>
      {children()}
    </Dynamic>
  );
}

/**
 * A link of the description. One to GitHub opens in the browser through Prompting Time; another
 * http(s) one, which Prompting Time does not open, says so on a click and shows its address with Copy
 * link; a fragment scrolls to its footnote; one around a saved image draws only the image; any other
 * draws its text.
 */
function DescriptionLink(props: { href: string; anchor: string | null; context: Context; children: JSX.Element }) {
  const context = props.context;
  const [noted, setNoted] = createSignal(false);
  const url = resolveHref(props.href, context.repo, context.head);
  const text = <>{props.children}</>;
  if (props.href.startsWith("wooper-image:")) return text;
  const anchor = props.anchor?.startsWith("user-content-") ? props.anchor : undefined;
  if (url?.startsWith("#")) {
    const target = decodeURIComponent(url.slice(1));
    return (
      <a
        href={url}
        class="w-link"
        data-anchor={anchor}
        onClick={(event) => {
          event.preventDefault();
          const root = context.root();
          const found = [target, `user-content-${target}`]
            .map((name) => root?.querySelector(`[data-anchor="${CSS.escape(name)}"]`))
            .find(Boolean);
          found?.scrollIntoView({ block: "nearest" });
        }}
      >
        {text}
      </a>
    );
  }
  if (!url || !/^https?:/.test(url)) return <span data-anchor={anchor}>{text}</span>;
  if (opens(url)) {
    return (
      <a
        href={url}
        class="w-link"
        title={`Open ${url}`}
        onClick={(event) => {
          event.preventDefault();
          context.open(url);
        }}
      >
        {text}
      </a>
    );
  }
  return (
    <>
      <a
        href={url}
        class="w-link"
        title={url}
        aria-expanded={noted() ? "true" : "false"}
        onClick={(event) => {
          event.preventDefault();
          setNoted(!noted());
        }}
      >
        {text}
      </a>
      <Show when={noted()}>
        <span class="desc-link-note">
          {" "}Prompting Time opens only GitHub links. <code>{url}</code> <CopyButton content={url} label="Copy link" />
        </span>
      </Show>
    </>
  );
}

/** In place of an image or video the page can't show: says so, with a link that opens the PR on GitHub. */
function NotShown(props: { what: string; why?: string; context: Context }) {
  return (
    <span class="desc-not-shown" title={props.why}>
      {props.what} not loaded ·{" "}
      <a
        href={props.context.prUrl}
        class="w-link"
        onClick={(event) => {
          event.preventDefault();
          props.context.open(props.context.prUrl);
        }}
      >
        Open on GitHub
      </a>
    </span>
  );
}

/** The saved image an img of the description shows, by its wooper-image:<n> address, or undefined. */
const savedIndex = (src: string) => {
  const index = /^wooper-image:(\d+)$/.exec(src)?.[1];
  return index === undefined ? undefined : Number(index);
};

/** An image of the description: the copy Wooper saved, read when it first shows, or why there is
 * none. A click shows it larger in the viewer, unless a link holds it, whose click opens the link. */
function ImageView(props: { src: string; alt: string; width?: string; height?: string; context: Context }) {
  const index = savedIndex(props.src);
  const saved = index === undefined ? undefined : props.context.images[index];
  const [url, setUrl] = createSignal<string | null>(null);
  const [failed, setFailed] = createSignal<string | null>(saved === undefined ? "Wooper didn't save it" : "error" in saved ? saved.error : null);
  onSettled(() => {
    if (failed() !== null || index === undefined) return;
    let current = true;
    props.context.image(index).then(
      (read) => current && setUrl(read.data_url),
      (error: unknown) => current && setFailed(error instanceof Error ? error.message : String(error)),
    );
    return () => {
      current = false;
    };
  });
  return (
    <Show when={failed() === null} fallback={<NotShown what="Image" why={`${props.alt ? `${props.alt}: ` : ""}${failed()}`} context={props.context} />}>
      <Show when={url()} fallback={<span class="desc-image-loading">Loading image…</span>}>
        {(read) => {
          const img = <img class="desc-image" src={read()} alt={props.alt} width={props.width} height={props.height} />;
          if (props.context.inLink) return img;
          return (
            <button type="button" class="desc-image-open" aria-label={`Show ${props.alt || "image"} larger`} onClick={(event) => props.context.view(index!, event.currentTarget)}>
              {img}
            </button>
          );
        }}
      </Show>
    </Show>
  );
}

/** Markdown or HTML that shows an image. */
const HAS_IMAGE = /!\[[^\]]*\]\(|<img\b/i;

/**
 * A review's PR description. When Wooper saved it as GitHub draws it, the page draws that HTML,
 * sanitized again, with its images from the copies Wooper saved; else the author's Markdown, with
 * images as their alt text, and "Loading images…" while wooper details reads it. Either way its
 * headings are h4 to h6, under the h3 "Description" (`demoted`), a link to GitHub opens in the
 * browser, and another link says Prompting Time opens only GitHub links and offers its address to
 * copy.
 */
export function Description(props: { store: PageStore; text: string }) {
  const store = props.store;
  const shown = () => store.state.shown;
  const opening = createFeedback();
  const open = (url: string) => void opening.run("Opening it on GitHub…", async () => (await store.openUrl(url), {}));
  let root: HTMLDivElement | undefined;
  const repo = () => shown()?.run?.repo ?? "";
  const pr = () => shown()?.run?.pr ?? 0;
  const head = () => shown()?.pr_details?.head_sha ?? shown()?.run?.head_sha ?? null;
  // The place among the drawing's viewable images of the one the viewer shows, or null when it is closed.
  const [viewing, setViewing] = createSignal<number | null>(null);
  let opener: HTMLElement | null = null;
  // Drawn again only when the HTML or what became of its images changes, not on every read of the
  // review, so an image read once stays.
  const source = createMemo(() => {
    const html = shown()?.description_html;
    return html ? JSON.stringify([html, shown()?.description_images ?? [], repo(), head()]) : null;
  });
  const drawn = createMemo(() => {
    const json = source();
    if (!json) return null;
    const [html, images, repoName, headSha] = JSON.parse(json) as [string, DescriptionImage[], string, string | null];
    // Each saved image is read once for the description and the viewer; a failed read is tried again.
    const reads = new Map<number, Promise<SavedImage>>();
    const image = (index: number) => {
      let read = reads.get(index);
      if (!read) {
        read = store.descriptionImage(index);
        read.catch(() => reads.delete(index));
        reads.set(index, read);
      }
      return read;
    };
    // DOMParser's document runs no script and loads nothing; only what drawNode keeps reaches the page.
    const body = new DOMParser().parseFromString(html, "text/html").body;
    // The saved images in the order the description shows them, each once, which j and k step through.
    const viewable: ViewerImage[] = [];
    for (const img of body.querySelectorAll("img")) {
      const index = savedIndex(img.getAttribute("src") ?? "");
      const saved = index === undefined ? undefined : images[index];
      if (index !== undefined && saved && "type" in saved && !viewable.some((v) => v.index === index)) {
        viewable.push({ index, alt: img.getAttribute("alt") ?? "", type: saved.type });
      }
    }
    const context: Context = {
      repo: repoName,
      head: headSha,
      prUrl: `https://github.com/${repoName}/pull/${pr()}`,
      images,
      image,
      open,
      view: (index, from) => {
        opener = from;
        setViewing(Math.max(0, viewable.findIndex((v) => v.index === index)));
      },
      root: () => root,
    };
    return { body, context, viewable };
  });
  // The Markdown's own links would open a window, which the frame may not; a click on one opens it
  // as the HTML's links do.
  const [noted, setNoted] = createSignal<string | null>(null);
  const markdownClick = (event: MouseEvent) => {
    const link = (event.target as Element | null)?.closest?.("a[href]");
    const href = link?.getAttribute("href") ?? "";
    if (!link || href.startsWith("#")) return;
    event.preventDefault();
    if (opens(href)) open(href);
    else setNoted(href);
  };
  return (
    <div class="desc" ref={(element: HTMLDivElement) => (root = element)}>
      <Show
        when={drawn()}
        fallback={
          <div onClick={markdownClick}>
            <Show when={store.readingDetails() && HAS_IMAGE.test(props.text)}>
              <p class="desc-image-loading">Loading images…</p>
            </Show>
            <Markdown content={demoteHeadings(props.text)} />
            <Show when={noted()}>
              {(url) => (
                <p class="desc-link-note">
                  Prompting Time opens only GitHub links. <code>{url()}</code> <CopyButton content={url()} label="Copy link" />
                </p>
              )}
            </Show>
          </div>
        }
      >
        {(parsed) => (
          <>
            <div class="pt-markdown desc-html">{drawNodes(parsed().body.childNodes, parsed().context)}</div>
            <Show when={viewing() !== null}>
              <ImageViewer
                images={parsed().viewable}
                start={viewing()!}
                load={parsed().context.image}
                openFile={store.openFile}
                openUrl={store.openUrl}
                prUrl={parsed().context.prUrl}
                opener={opener}
                onClose={() => setViewing(null)}
              />
            </Show>
          </>
        )}
      </Show>
      <FeedbackLine line={opening.line()} held={false} />
    </div>
  );
}
