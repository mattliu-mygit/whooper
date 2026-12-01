import { createMemo, createSignal, onSettled, Show } from "solid-js";
import { CopyButton, Markdown } from "@prompting-time/ui";
import { Dynamic, type JSX } from "@solidjs/web";
import manifest from "../../../prompting-time-plugin.json";
import { createFeedback, FeedbackLine } from "../feedback";
import type { DescriptionImage } from "../protocol";
import type { PageStore } from "../store";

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

/** What drawing the description's HTML needs from the page: the review's PR, its saved images, and
 * how to open a GitHub address. */
interface Context {
  repo: string;
  head: string | null;
  prUrl: string;
  images: readonly DescriptionImage[];
  image(index: number): Promise<string>;
  open(url: string): void;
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
 * attributes only, so no script, style, or event handler gets through, and links and images as the
 * page opens and shows them. */
function drawNode(node: ChildNode, context: Context): JSX.Element {
  if (node.nodeType === Node.TEXT_NODE) return node.textContent;
  if (node.nodeType !== Node.ELEMENT_NODE) return null;
  const element = node as Element;
  const name = element.localName;
  if (DROPPED.has(name)) return null;
  const children = () => drawNodes(element.childNodes, context);
  switch (name) {
    case "a":
      return <DescriptionLink href={element.getAttribute("href") ?? ""} anchor={element.getAttribute("id")} context={context}>{children()}</DescriptionLink>;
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
  // GitHub names the targets of its footnote links user-content-…; the page keeps those names as
  // data-anchor, not id, so two drawings of one description name no element twice.
  const anchor = element.getAttribute("id");
  return (
    <Dynamic component={name} {...keptAttributes(element, name)} data-anchor={anchor?.startsWith("user-content-") ? anchor : undefined}>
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
  if (props.href.startsWith("whooper-image:")) return text;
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

/** An image of the description: the copy Whooper saved, read when it first shows, or why there is none. */
function ImageView(props: { src: string; alt: string; width?: string; height?: string; context: Context }) {
  const index = /^whooper-image:(\d+)$/.exec(props.src)?.[1];
  const saved = index === undefined ? undefined : props.context.images[Number(index)];
  const [url, setUrl] = createSignal<string | null>(null);
  const [failed, setFailed] = createSignal<string | null>(saved === undefined ? "Whooper didn't save it" : "error" in saved ? saved.error : null);
  onSettled(() => {
    if (failed() !== null || index === undefined) return;
    let current = true;
    props.context.image(Number(index)).then(
      (read) => current && setUrl(read),
      (error: unknown) => current && setFailed(error instanceof Error ? error.message : String(error)),
    );
    return () => {
      current = false;
    };
  });
  return (
    <Show when={failed() === null} fallback={<NotShown what="Image" why={`${props.alt ? `${props.alt}: ` : ""}${failed()}`} context={props.context} />}>
      <Show when={url()} fallback={<span class="desc-image-loading">Loading image…</span>}>
        {(read) => <img class="desc-image" src={read()} alt={props.alt} width={props.width} height={props.height} />}
      </Show>
    </Show>
  );
}

/** Markdown or HTML that shows an image. */
const HAS_IMAGE = /!\[[^\]]*\]\(|<img\b/i;

/**
 * A review's PR description. When Whooper saved it as GitHub draws it, the page draws that HTML,
 * sanitized again, with its images from the copies Whooper saved; else the author's Markdown, with
 * images as their alt text, and "Loading images…" while whooper details reads it. Either way a
 * link to GitHub opens in the browser, and another link says Prompting Time opens only GitHub links
 * and offers its address to copy.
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
    const context: Context = {
      repo: repoName,
      head: headSha,
      prUrl: `https://github.com/${repoName}/pull/${pr()}`,
      images,
      image: (index) => store.descriptionImage(index),
      open,
      root: () => root,
    };
    // DOMParser's document runs no script and loads nothing; only what drawNode keeps reaches the page.
    return { body: new DOMParser().parseFromString(html, "text/html").body, context };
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
            <Markdown content={props.text} />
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
        {(parsed) => <div class="pt-markdown desc-html">{drawNodes(parsed().body.childNodes, parsed().context)}</div>}
      </Show>
      <FeedbackLine feedback={opening} held={false} />
    </div>
  );
}
