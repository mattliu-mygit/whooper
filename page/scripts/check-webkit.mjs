// Shows the built page in WebKit as Prompting Time shows it, in an iframe sandboxed to scripts only
// and served with Prompting Time's page policy, with dev/host.ts's fake host. It checks that the
// diff draws after the page's files change on disk while it is open, as when Whooper is rebuilt,
// and that a page whose files changed before it loaded says so in place of a blank diff, then draws
// it once reloaded. Run `npx playwright install webkit` once, then `npm run check:webkit`.
import { cpSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { extname, join } from "node:path";
import solid from "@solidjs/vite-plugin";
import { webkit } from "playwright";
import { build } from "vite";

const page = new URL("..", import.meta.url).pathname;
// Prompting Time's PAGE_CSP, from its src-tauri/src/plugin_pages.rs; this server stands in for pt-plugin:.
const PAGE_CSP =
  "default-src 'none'; script-src pt-plugin:; style-src pt-plugin: 'unsafe-inline'; img-src pt-plugin: data:; font-src pt-plugin: data:; connect-src 'none'; form-action 'none'; base-uri 'none'";
// A fake host's review of Go files with no overview, which opens on its Diff.
const REVIEW = { run: "20310727T010246Z-101", title: "refactor(cache): separate the cache configuration", file: "internal/cacheconfig/config_test.go" };
const TYPES = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".woff2": "font/woff2" };

const scratch = mkdtempSync(join(tmpdir(), "whooper-webkit-"));
const built = join(scratch, "page");
const host = join(scratch, "host");

/**
 * A copy of the page without the chunks the next build would rename, those that import the entry,
 * whose name changes with any change to the page's code, or import such a chunk.
 */
function rebuiltWithoutRenamed(name, { gone }) {
  const copy = join(scratch, name);
  cpSync(built, copy, { recursive: true });
  const assets = join(copy, "assets");
  const chunks = readdirSync(assets).filter((file) => file.endsWith(".js"));
  const imports = new Map(chunks.map((file) => [file, [...readFileSync(join(assets, file), "utf8").matchAll(/from\s*"\.\/([^"]+)"/g)].map((m) => m[1])]));
  const renamed = new Set(chunks.filter((file) => file.startsWith("index-")));
  for (let grew = true; grew; ) {
    grew = false;
    for (const [file, imported] of imports) if (!renamed.has(file) && imported.some((other) => renamed.has(other))) grew = renamed.add(file);
  }
  for (const file of renamed) if (!file.startsWith("index-") && gone(file)) rmSync(join(assets, file));
  return copy;
}

async function main() {
  await build({ root: page, configFile: join(page, "vite.config.ts"), logLevel: "warn", build: { outDir: built, emptyOutDir: true } });
  await build({ root: join(page, "dev"), configFile: false, base: "./", plugins: [solid()], logLevel: "warn", build: { outDir: host, emptyOutDir: true } });
  const rebuilt = rebuiltWithoutRenamed("rebuilt", { gone: () => true });

  let served = built;
  let origin = "";
  const server = createServer((request, response) => {
    const path = new URL(request.url, origin).pathname;
    const [root, file] = path.startsWith("/host/") ? [host, path.slice("/host".length)] : [served, path];
    const full = join(root, file);
    if (!full.startsWith(root) || !statSync(full, { throwIfNoEntry: false })?.isFile()) {
      response.writeHead(404, { "access-control-allow-origin": "null" }).end();
      return;
    }
    const headers = { "content-type": TYPES[extname(full)] ?? "application/octet-stream", "cache-control": "no-store" };
    if (root !== host) Object.assign(headers, { "access-control-allow-origin": "null", "x-content-type-options": "nosniff", "content-security-policy": PAGE_CSP.replaceAll("pt-plugin:", origin) });
    response.writeHead(200, headers).end(readFileSync(full));
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  origin = `http://127.0.0.1:${server.address().port}`;
  const browser = await webkit.launch();
  try {
    /** A new tab, which shares no cached file with the last one, and what the checks do in it. */
    const open = async () => {
      const tab = await browser.newPage({ viewport: { width: 1400, height: 900 } });
      const frame = tab.frameLocator("iframe");
      const pageFrame = () => tab.frames().find((candidate) => candidate !== tab.mainFrame());
      const until = async (what, check) => {
        for (let tries = 0; tries < 75; tries++) {
          // A check made while the page reloads finds no page to ask, and asks again.
          if (await check().catch(() => false)) return;
          await tab.waitForTimeout(200);
        }
        throw new Error(`Timed out waiting until ${what}.`);
      };
      const drawn = async () => {
        await frame.getByRole("article", { name: REVIEW.file }).waitFor();
        await until("the diff draws its lines", () =>
          pageFrame().evaluate(() => (document.querySelector("diffs-container")?.shadowRoot?.querySelectorAll("[data-line]").length ?? 0) > 0),
        );
      };
      return { tab, frame, pageFrame, until, drawn };
    };

    // Whooper is rebuilt while the page shows the Reviews list, before it drew any diff.
    const first = await open();
    await first.tab.goto(`${origin}/host/index.html`);
    await first.frame.getByText(REVIEW.title).first().waitFor();
    await first.until("the page has loaded the chunks it preloads", () =>
      first.pageFrame().evaluate(() => {
        const loaded = new Set(performance.getEntriesByType("resource").map((entry) => entry.name));
        return [...document.querySelectorAll("link[rel=modulepreload]")].every((link) => loaded.has(link.href));
      }),
    );
    served = rebuilt;
    await first.frame.getByText(REVIEW.title).first().click();
    await first.drawn();
    console.log("ok: the diff draws after the page's files changed while it was open");

    // The page loads while the files are changing, and its preloaded chunks are gone.
    const second = await open();
    await second.tab.goto(`${origin}/host/index.html?review=${REVIEW.run}`);
    const problem = second.frame.getByRole("alert", { name: "Couldn't show the diff" }).first();
    await problem.getByText("Whooper's page changed on disk since it opened").waitFor();
    served = built;
    await problem.getByRole("button", { name: "Reload the page" }).click();
    await problem.waitFor({ state: "detached" });
    await second.drawn();
    console.log("ok: a page whose files changed before it loaded says so, and draws the diff once reloaded");
  } finally {
    await browser.close();
    server.close();
  }
}

main()
  .catch((error) => {
    console.error(error);
    process.exitCode = 1;
  })
  .finally(() => rmSync(scratch, { recursive: true, force: true }));
