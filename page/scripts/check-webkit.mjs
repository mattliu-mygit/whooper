// Shows the built page in WebKit as Prompting Time shows it, in an iframe sandboxed to scripts only
// and served with Prompting Time's page policy, with dev/host.ts's fake host. It checks that the
// diff draws after the page's files change on disk while it is open, as when Wooper is rebuilt,
// that a page whose files changed before it loaded says so in place of a blank diff, then draws
// it once reloaded, and that in a narrow window a long line scrolled right stays scrolled once the
// scroll ends and after the page reads the review again, as it does when Prompting Time says files
// changed, and that typing in a draft comment's editor keeps its text and caret while running reviews
// change their files and a terminal adds comments to the same file, that each of the walkthrough's
// sections opens and folds from the keyboard, that ⌘F finds in the walkthrough
// and in a Diff file it opens, painting CSS highlights inside the diff's shadow root, that the
// PR's description shows the images Wooper saved and opens one larger in the image viewer, which
// zooms, moves, and steps through them, and that a file's regions of code fold,
// underline, pick, and open for ⌘F, that the walkthrough's decision bar folds and opens with Hide
// and d, that the Diff keeps its dense rows, that small quiet text, the Diff's gap rows, and every draft comment's text
// keep 4.5:1 or more on their backgrounds in both themes, the settings search's count and the
// words it marks included, and that a left-out draft comment's background differs from an included one's, and that a review waiting in Reviewing's queue drags
// by its handle and moves with Alt+↑, and the next round's drags up into the running round's, and
// that an approval's command and answers wrap inside its banner in a narrow pane, and that in a
// 480-pixel pane the tabs fold so the list's buttons stay inside it, the Ask panel covers the
// review and no longer says to select text in it, the walkthrough's scroller ends above the folded
// Decide button, and the Diff is unified, and that at 440 and 320 pixels each details line, a row's
// and a review header's, keeps to one line, dropping whole what doesn't fit, and the header's PR link
// shows its whole focus ring there, and that at 320 pixels an Ask conversation's composer keeps its
// level chip, context ring, model picker, and Send side by side, and that at 440 and 360 pixels the
// find bar stays inside the pane, the review's header folds its actions into a ⋯ menu, the side
// columns' rails join the tabs' one rail, and a stack's panel covers the review. Run
// `npx playwright install webkit` once, then `npm run check:webkit`.
import { cpSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { extname, join } from "node:path";
import solid from "@solidjs/vite-plugin";
import { webkit } from "playwright";
import { PROTOCOL_VERSION } from "solid-ditto/plugin-page";
import { build } from "vite";

const page = new URL("..", import.meta.url).pathname;
// Prompting Time's PAGE_CSP, from its src-tauri/src/plugin_pages.rs; this server stands in for pt-plugin:.
const PAGE_CSP =
  "default-src 'none'; script-src pt-plugin: 'wasm-unsafe-eval'; worker-src blob:; style-src pt-plugin: 'unsafe-inline'; img-src pt-plugin: data:; font-src pt-plugin: data:; connect-src 'none'; form-action 'none'; base-uri 'none'";
// A fake host's review of Go files with no overview, which opens on its Diff.
const REVIEW = { run: "20310727T010246Z-101", title: "refactor(cache): separate the cache configuration", file: "internal/cacheconfig/config_test.go" };
// A fake host's review with an overview, which opens on its walkthrough of two files' code.
const WALKTHROUGH_RUN = "20310727T020000Z-131";
// The fake host's names review, which ?reviews=approval runs with its agent waiting on an approval.
const NAME_RUN = "20310727T021000Z-133";
const TYPES = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".woff2": "font/woff2" };

const scratch = mkdtempSync(join(tmpdir(), "wooper-webkit-"));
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
    const open = async (viewport = { width: 1400, height: 900 }) => {
      const tab = await browser.newPage({ viewport });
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
      /**
       * Says files changed, as Prompting Time does, and waits until the page asked for the review
       * again and had time to show the reply.
       */
      const reread = async () => {
        const before = await tab.evaluate(() => window.reviewReads ?? 0);
        await tab.evaluate((version) => document.querySelector("iframe").contentWindow.postMessage({ version, type: "changed", files: null }, "*"), PROTOCOL_VERSION);
        await until("the page reads the review again", () => tab.evaluate((count) => (window.reviewReads ?? 0) > count, before));
        await tab.waitForTimeout(1000);
      };
      // Counts the page's calls of show-review, which reach this window, the host's.
      await tab.addInitScript(() =>
        window.addEventListener("message", (event) => {
          if (event.data?.type === "call" && event.data.action === "show-review") window.reviewReads = (window.reviewReads ?? 0) + 1;
        }),
      );
      return { tab, frame, pageFrame, until, drawn, reread };
    };

    // Wooper is rebuilt while the page shows the Reviews list, before it drew any diff.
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
    await problem.getByText("Wooper's page changed on disk since it opened").waitFor();
    served = built;
    await problem.getByRole("button", { name: "Reload the page" }).click();
    await problem.waitFor({ state: "detached" });
    await second.drawn();
    console.log("ok: a page whose files changed before it loaded says so, and draws the diff once reloaded");

    // A narrow window: the Diff's long lines scroll in their own box.
    const narrow = await open({ width: 960, height: 600 });
    await narrow.tab.goto(`${origin}/host/index.html?review=${REVIEW.run}`);
    await narrow.drawn();
    // The diff's code column whose lines run furthest past its edge.
    const code = await narrow.pageFrame().evaluateHandle(() => {
      const columns = [...document.querySelector("diffs-container").shadowRoot.querySelectorAll("code")].filter((column) => column.scrollWidth > column.clientWidth);
      return columns.sort((a, b) => b.scrollWidth - b.clientWidth - (a.scrollWidth - a.clientWidth))[0] ?? null;
    });
    if (!(await code.evaluate((column) => column !== null))) throw new Error("No line of the diff runs past its column at 960 pixels wide.");
    // -1 for a column the diff took out, having drawn itself anew.
    const scrolled = () => code.evaluate((column) => (column.isConnected ? column.scrollLeft : -1));
    const box = await code.evaluate((column) => {
      const rect = column.getBoundingClientRect();
      return { x: rect.x + rect.width / 2, y: rect.y + Math.min(rect.height / 2, 40) };
    });
    const iframe = await (await narrow.pageFrame().frameElement()).boundingBox();
    await narrow.tab.mouse.move(iframe.x + box.x, iframe.y + box.y);
    // A trackpad's sideways swipe, then a pause past the 300 ms in which Pierre keeps a split diff's two sides scrolled together.
    for (let i = 0; i < 8; i++) {
      await narrow.tab.mouse.wheel(30, 0);
      await narrow.tab.waitForTimeout(16);
    }
    await narrow.tab.waitForTimeout(800);
    const swiped = await scrolled();
    if (!(swiped > 0)) throw new Error(`The diff's code did not stay scrolled after a sideways swipe: scrollLeft ${swiped}.`);
    await narrow.reread();
    if ((await scrolled()) !== swiped) throw new Error(`The diff's code went from scrollLeft ${swiped} to ${await scrolled()} when the page read the review again.`);
    await code.evaluate((column) => (column.scrollLeft = 60));
    await narrow.tab.waitForTimeout(800);
    if ((await scrolled()) !== 60) throw new Error(`The diff's code went from scrollLeft 60 to ${await scrolled()} once set.`);
    await narrow.reread();
    if ((await scrolled()) !== 60) throw new Error(`The diff's code went from scrollLeft 60 to ${await scrolled()} when the page read the review again.`);
    console.log("ok: in a narrow window, a long line scrolled right stays scrolled once the scroll ends and after the page reads the review again");

    // A narrow pane: an approval's long command and its answers wrap inside the banner.
    const asked = await open({ width: 380, height: 700 });
    await asked.tab.goto(`${origin}/host/index.html?reviews=approval&review=${NAME_RUN}`);
    const approval = asked.frame.getByRole("alert", { name: "The agent asks: Ran git, gh, echo" });
    await approval.waitFor();
    await approval.getByRole("button", { name: "Guide" }).click();
    await approval.getByRole("textbox", { name: "Your guidance to the agent" }).waitFor();
    const answers = await approval.getByRole("button").allTextContents();
    if (answers.join(", ") !== "Approve, Reject, Guide, Send guidance") throw new Error(`The approval offers ${answers.join(", ")}, not Approve, Reject, Guide, and Send guidance.`);
    const outside = await approval.evaluate((banner) => {
      const edge = banner.getBoundingClientRect();
      const out = [...banner.querySelectorAll("*")].filter((element) => {
        const box = element.getBoundingClientRect();
        return box.width > 0 && (box.right > edge.right + 0.5 || box.left < edge.left - 0.5);
      });
      return { banner: banner.scrollWidth > banner.clientWidth || edge.right > document.documentElement.clientWidth + 0.5, out: out.map((element) => element.textContent.trim().slice(0, 40)) };
    });
    if (outside.banner || outside.out.length > 0) throw new Error(`At 380 pixels wide the approval runs past its banner: ${JSON.stringify(outside)}.`);
    await asked.tab.close();
    console.log("ok: at 380 pixels wide an approval's command and its Approve, Reject, and Guide wrap inside its banner");

    // The walkthrough's code: a re-read that changes nothing keeps every line as drawn, and so where it is scrolled.
    const walk = await open({ width: 960, height: 600 });
    await walk.tab.goto(`${origin}/host/index.html?review=${WALKTHROUGH_RUN}`);
    await walk.frame.getByRole("navigation", { name: "Walkthrough" }).waitFor();
    await walk.until("the walkthrough draws its files' code", () =>
      walk.pageFrame().evaluate(() => {
        const diffs = [...document.querySelectorAll("diffs-container")];
        return diffs.length > 1 && diffs.every((diff) => (diff.shadowRoot?.querySelectorAll("[data-line]").length ?? 0) > 0);
      }),
    );
    await walk.tab.waitForTimeout(500);
    await walk.pageFrame().evaluate(() => {
      window.drawnLines = [...document.querySelectorAll("diffs-container")].flatMap((diff) => [...diff.shadowRoot.querySelectorAll("[data-line]")]);
    });
    await walk.reread();
    if (!(await walk.pageFrame().evaluate(() => window.drawnLines.every((line) => line.isConnected))))
      throw new Error("The walkthrough drew its code anew when the page read the review again, which scrolls a long line back to its start.");
    console.log("ok: the walkthrough keeps its code as drawn when the page reads the review again");

    // Every section folds behind its title: What Wooper checked and didn't starts folded, taking no
    // room, the rest open, About this PR first; Enter and Space on each title open and fold it.
    const parts = await walk.frame.locator("[data-part] > h3 > button").evaluateAll((buttons) => buttons.map((button) => button.closest("[data-part]").getAttribute("data-part")));
    if (parts.join(" ") !== "explainer description places calls checked co-change layers") throw new Error(`The walkthrough's sections are ${parts.join(", ")}.`);
    for (const part of parts) {
      const fold = walk.frame.locator(`[data-part="${part}"] > h3 > button`);
      const bodyHeight = () => fold.evaluate((button) => document.getElementById(button.getAttribute("aria-controls")).getBoundingClientRect().height);
      const startsOpen = part !== "checked";
      const isOpen = async () => (await fold.getAttribute("aria-expanded")) === "true" && (await bodyHeight()) > 0;
      const isFolded = async () => (await fold.getAttribute("aria-expanded")) === "false" && (await bodyHeight()) === 0;
      if (!(await (startsOpen ? isOpen() : isFolded()))) throw new Error(`The ${part} section did not start ${startsOpen ? "open" : "folded"}.`);
      await fold.focus();
      await fold.press("Enter");
      if (!(await (startsOpen ? isFolded() : isOpen()))) throw new Error(`Enter on the ${part} section's title did not ${startsOpen ? "fold" : "open"} it.`);
      await fold.press(" ");
      if (!(await (startsOpen ? isOpen() : isFolded()))) throw new Error(`Space on the ${part} section's title did not ${startsOpen ? "open" : "fold"} it again.`);
    }
    console.log("ok: every section folds behind its title, About this PR first and the checks folded at first, and Enter and Space open and fold each");

    // The decision bar: Decide opens it, Hide folds it back with the focus on Decide, which WebKit
    // gives no button a click focuses, and d opens and folds it, keeping the message typed so far.
    const decision = walk.frame.getByRole("group", { name: "Your decision" });
    const focusedClass = () => walk.pageFrame().evaluate(() => document.activeElement?.className ?? "");
    const choiceFocused = () => walk.pageFrame().evaluate(() => document.activeElement?.matches("input[type=radio]:checked") ?? false);
    await walk.frame.getByRole("button", { name: /^Decide / }).click();
    // The choice takes the focus a frame after the bar shows; typing before that would type on it.
    await walk.until("the bar's choice takes the focus once Decide opens it", choiceFocused);
    const message = decision.getByRole("textbox", { name: "Review message" });
    await message.pressSequentially("Thanks, d is a letter here");
    if (!(await decision.isVisible())) throw new Error("Typing d in the review's message folded the decision bar.");
    await decision.getByRole("button", { name: "Hide" }).click();
    await decision.waitFor({ state: "detached" });
    await walk.until("Decide takes the focus once Hide folds the bar", async () => (await focusedClass()).includes("decide-open"));
    await walk.tab.keyboard.press("d");
    await decision.waitFor();
    if ((await message.inputValue()) !== "Thanks, d is a letter here") throw new Error(`The decision bar's message was "${await message.inputValue()}" once d opened it again.`);
    await walk.until("the bar's choice takes the focus once d opens it", choiceFocused);
    await walk.tab.keyboard.press("d");
    await decision.waitFor({ state: "detached" });
    console.log("ok: Hide and d fold the decision bar to Decide and d opens it again, with the focus and the typed message kept");

    // Typing in a draft comment's editor while running reviews rewrite their logs, which the page
    // reads nothing again for, and a terminal adds comments on the same file, which draws it again
    // once the focus leaves the editor.
    const typing = await open();
    await typing.tab.goto(`${origin}/host/index.html?review=${REVIEW.run}`);
    await typing.drawn();
    await typing.tab.waitForTimeout(1000);
    const card = typing.frame.getByRole("region", { name: /^Draft comment on config_test\.go/ }).first();
    await card.getByRole("button", { name: "Edit" }).click();
    const editor = card.getByRole("textbox", { name: "Comment" });
    await editor.waitFor();
    await typing.tab.waitForTimeout(300);
    await editor.press("End");
    let text = await editor.inputValue();
    let caret = text.length;
    const reads = await typing.tab.evaluate(() => window.reviewReads ?? 0);
    const other = "20310727T030000Z-150";
    let tick = 0;
    const changing = setInterval(() => {
      tick += 1;
      void typing.tab
        .evaluate(
          ([version, run, other, tick]) => {
            const files = [`runs/${other}/stdout.log`, `runs/${other}/transcript.json`, `runs/${other}/tmp/go-build${tick}/a.o`, `runs/${run}/stderr.log`];
            document.querySelector("iframe").contentWindow.postMessage({ version, type: "changed", files }, "*");
            if (tick % 2 === 0) window.wooperHost.changeFromElsewhere(run, "add", "internal/cacheconfig/config_test.go", "RIGHT", String(38 + tick / 2), `From a terminal ${tick}`);
          },
          [PROTOCOL_VERSION, REVIEW.run, other, tick],
        )
        .catch(() => {});
    }, 500);
    try {
      for (let i = 0; i < 16; i++) {
        await typing.tab.keyboard.type("x");
        text = `${text.slice(0, caret)}x${text.slice(caret)}`;
        caret += 1;
        if (i % 3 === 0) {
          await typing.tab.keyboard.press("ArrowLeft");
          caret -= 1;
        }
        await typing.tab.waitForTimeout(200);
      }
    } finally {
      clearInterval(changing);
    }
    await typing.tab.waitForTimeout(600);
    const typed = await typing.pageFrame().evaluate(() => {
      const box = document.activeElement;
      return { label: box?.getAttribute("aria-label"), value: box?.value, start: box?.selectionStart, end: box?.selectionEnd };
    });
    if (typed.label !== "Comment") throw new Error(`The draft comment's editor lost the focus to ${typed.label ?? "the page"} while files changed.`);
    if (typed.value !== text) throw new Error(`The editor holds ${JSON.stringify(typed.value.slice(-40))}, not the typed ${JSON.stringify(text.slice(-40))}.`);
    if (typed.start !== caret || typed.end !== caret) throw new Error(`The caret went from ${caret} to ${typed.start}-${typed.end} while files changed.`);
    if ((await typing.tab.evaluate(() => window.reviewReads ?? 0)) !== reads) throw new Error("The page read the review again for files nothing on it shows.");
    if (tick < 6) throw new Error(`Only ${tick} change events fired while typing.`);
    // The focus leaves the editor; the terminal's comments show, and the editor keeps its text.
    await typing.frame.getByRole("heading", { level: 1 }).first().click();
    await typing.frame.getByText("From a terminal 2").first().waitFor();
    if ((await editor.inputValue()) !== text) throw new Error("The editor lost its text once the terminal's comments showed.");
    console.log("ok: typing in a draft comment keeps its text and caret while files change, and what changed shows once the focus leaves");

    // Find in the review: ⌘F reaches the page in its sandboxed iframe, and the matches take CSS
    // highlights, in the page and inside the diff's shadow roots, where the match in a file the Diff
    // doesn't show opens that file and paints its line.
    const find = await open();
    await find.tab.goto(`${origin}/host/index.html?review=${WALKTHROUGH_RUN}`);
    await find.frame.getByRole("navigation", { name: "Walkthrough" }).waitFor();
    await find.frame.getByRole("region", { name: "Verdict" }).click();
    await find.tab.keyboard.press("Meta+f");
    const findBox = find.frame.getByRole("textbox", { name: "Find in this review" });
    await findBox.waitFor();
    if (!(await findBox.evaluate((box) => box === document.activeElement))) throw new Error("⌘F opened the find bar without the focus in its box.");
    await find.tab.keyboard.type("policy");
    const findCount = find.frame.getByRole("search", { name: "Find in this review" }).getByRole("status");
    await find.until("the find bar counts the walkthrough's matches", async () => /^1 of \d+$/.test(await findCount.textContent()));
    const painted = () =>
      find.pageFrame().evaluate(() => ({
        api: typeof CSS.highlights?.get === "function",
        all: CSS.highlights?.get("wooper-find")?.size ?? 0,
        current: CSS.highlights?.get("wooper-find-current")?.size ?? 0,
        marked: document.querySelectorAll("[data-find-hit], [data-find-current]").length,
      }));
    const walkPaint = await painted();
    if (!walkPaint.api || walkPaint.current !== 1 || walkPaint.all < 2 || walkPaint.marked !== 0)
      throw new Error(`The walkthrough's matches did not take CSS highlights: ${JSON.stringify(walkPaint)}.`);
    await find.frame.getByRole("button", { name: "Diff", exact: true }).click();
    await find.until("the Diff draws its file", () => find.pageFrame().evaluate(() => (document.querySelector("diffs-container")?.shadowRoot?.querySelectorAll("[data-line]").length ?? 0) > 0));
    await findBox.fill("try_once(body)");
    await find.until("the find opens client.rs, the file with the match", async () =>
      (await find.frame.getByRole("button", { name: /client\.rs/ }).getAttribute("aria-current")) === "true",
    );
    // The current match's line inside the shadow root, and its box on the screen.
    const line = async () =>
      find.pageFrame().evaluate(() => {
        for (const host of document.querySelectorAll("diffs-container")) {
          // The Diff's own file, not the walkthrough's block of it, which stays mounted while hidden.
          if (host.getClientRects().length === 0) continue;
          const root = host.shadowRoot;
          const rows = [...(root?.querySelectorAll("[data-line]") ?? [])];
          const row = rows.find((candidate) => candidate.textContent.includes("try_once(body)"));
          if (!row) continue;
          // Another line of code, which the find doesn't paint, to tell the highlight from other changes.
          const other = rows.find((candidate) => candidate !== row && candidate.textContent.trim() !== "");
          const styled = root.adoptedStyleSheets.some((sheet) => [...sheet.cssRules].some((rule) => rule.cssText.includes("wooper-find-current")));
          const rect = (element) => {
            const box = element.getBoundingClientRect();
            return { x: box.x, y: box.y, width: box.width, height: box.height };
          };
          return { styled, box: rect(row), other: rect(other) };
        }
        return null;
      });
    // The shadow root takes the highlights' rules once the find bar reads the drawn line.
    // The find bar reads the page again 40 ms after it last changed, and paints the match it then draws.
    await find.until(
      "the match's line draws, its shadow root styled for the highlights",
      async () => (await line())?.styled === true && /^1 of 1$/.test(await findCount.textContent()) && (await painted()).current === 1,
    );
    const drawnLine = await line();
    const diffPaint = await painted();
    if (diffPaint.current !== 1 || diffPaint.marked !== 0) throw new Error(`The Diff's match did not take a CSS highlight: ${JSON.stringify(diffPaint)}.`);
    await find.tab.waitForTimeout(300);
    const frameBox = await (await find.pageFrame().frameElement()).boundingBox();
    const clipOf = (box) => ({ x: frameBox.x + box.x, y: frameBox.y + box.y, width: box.width, height: box.height });
    const lit = await find.tab.screenshot({ clip: clipOf(drawnLine.box) });
    const control = await find.tab.screenshot({ clip: clipOf(drawnLine.other) });
    await findBox.press("Escape");
    await find.tab.waitForTimeout(300);
    if (!control.equals(await find.tab.screenshot({ clip: clipOf(drawnLine.other) }))) throw new Error("A line without a match changed when the find bar closed.");
    if (lit.equals(await find.tab.screenshot({ clip: clipOf(drawnLine.box) }))) throw new Error("The find highlight did not paint the diff's line.");
    if ((await painted()).current !== 0) throw new Error("Esc left the find highlights on.");
    console.log("ok: ⌘F finds in the walkthrough and in a file the Diff doesn't show, with CSS highlights painted inside the diff's shadow root");

    // The PR's description shows the images Wooper saved, as data URLs, which the page policy allows.
    const media = await open({ width: 1440, height: 900 });
    await media.tab.goto(`${origin}/host/index.html?review=${WALKTHROUGH_RUN}&description=media`);
    const shot = media.frame.locator(".walk-description").getByRole("img", { name: "Upload retries" });
    await shot.waitFor();
    await media.until("the description's screenshot loads", () => shot.evaluate((image) => image.complete && image.naturalWidth === 640));
    console.log("ok: the PR's description shows its saved images under Prompting Time's page policy");

    // A click shows the screenshot in the viewer, fit to the window; ⌘+ zooms, a drag moves it, j and
    // k step to the badge and back, and Esc closes it, giving the focus back to the screenshot.
    await media.frame.getByRole("button", { name: "Show Upload retries larger" }).click();
    const viewer = media.frame.getByRole("dialog", { name: "Upload retries" });
    const big = viewer.locator(".viewer-image");
    await media.until("the viewer shows the screenshot", () => big.evaluate((image) => image.complete && image.naturalWidth === 640));
    const bigBox = () => big.boundingBox();
    const fitBox = await bigBox();
    if (Math.round(fitBox.width) !== 640) throw new Error(`The viewer fit the 640 px screenshot to ${fitBox.width} px, not its own size.`);
    // Five steps of 1.25 make it 1953 px wide, wider than the window, so it can move.
    for (let press = 0; press < 5; press++) await media.tab.keyboard.press("Meta+Equal");
    await media.until("⌘+ zooms the screenshot", async () => Math.round((await bigBox()).width) === 1953);
    const before = await bigBox();
    await media.tab.mouse.move(before.x + before.width / 2, before.y + before.height / 2);
    await media.tab.mouse.down();
    await media.tab.mouse.move(before.x + before.width / 2 - 120, before.y + before.height / 2, { steps: 4 });
    await media.tab.mouse.up();
    const after = await bigBox();
    if (Math.round(before.x - after.x) !== 120) throw new Error(`A 120 px drag moved the zoomed screenshot ${before.x - after.x} px.`);
    await media.tab.keyboard.press("k");
    await media.frame.getByRole("dialog", { name: "CI" }).waitFor();
    await media.tab.keyboard.press("j");
    await viewer.waitFor();
    await media.tab.keyboard.press("Escape");
    await viewer.waitFor({ state: "detached" });
    const focused = await media.pageFrame().evaluate(() => document.activeElement?.getAttribute("aria-label"));
    if (focused !== "Show Upload retries larger") throw new Error(`Esc left the focus on ${focused}, not the screenshot.`);
    console.log("ok: the image viewer fits, zooms with ⌘+, moves with a drag, steps with j and k, and closes with Esc in WebKit");

    // Regions of code: a new TypeScript file's imports fold to their first line in WebKit, the
    // functions named most take their underlines as CSS highlights in the diff's shadow root, a click
    // on a name picks it and Esc clears it, and ⌘F opens the fold that holds a match.
    const regions = await open();
    await regions.tab.goto(`${origin}/host/index.html?patch=regions&review=${REVIEW.run}`);
    await regions.frame.getByRole("button", { name: /ResultsBoardProject\.ts/ }).click();
    const ts = "web/src/evaluations/ResultsBoardProject.ts";
    const rowHeight = (line) =>
      regions.pageFrame().evaluate(
        ({ ts, line }) => document.querySelector(`article[data-path="${ts}"] diffs-container`)?.shadowRoot?.querySelector(`[data-line="${line}"]`)?.getBoundingClientRect().height ?? -1,
        { ts, line },
      );
    await regions.until("the TypeScript file's imports fold to their first line", async () => (await rowHeight(1)) > 0 && (await rowHeight(3)) === 0);
    await regions.until("the three functions named most take CSS highlights", () =>
      regions.pageFrame().evaluate(() => [1, 2, 3].every((n) => (CSS.highlights.get(`wooper-helper-${n}`)?.size ?? 0) >= 3)),
    );
    const outline = regions.frame.getByRole("group", { name: "Outline of ResultsBoardProject.ts" });
    const chips = () => outline.locator(".w-regions-chip").allTextContents();
    const regionsFrame = await (await regions.pageFrame().frameElement()).boundingBox();
    /** Clicks line `line`'s row in the diff's shadow root where the mouse would. */
    const clickLine = async (line) => {
      const box = await regions.pageFrame().evaluate(
        ({ ts, line }) => {
          const row = document.querySelector(`article[data-path="${ts}"] diffs-container`).shadowRoot.querySelector(`[data-line="${line}"]`);
          row.scrollIntoView({ block: "center" });
          const rect = row.getBoundingClientRect();
          return { x: rect.x + Math.min(rect.width / 2, 200), y: rect.y + rect.height / 2 };
        },
        { ts, line },
      );
      await regions.tab.mouse.click(regionsFrame.x + box.x, regionsFrame.y + box.y);
    };
    // A click on a fold's first line opens it, and another folds it again; a click on a folded
    // region's name in the outline opens it.
    await clickLine(1);
    await regions.until("a click on the imports' first line opens them", async () => (await rowHeight(3)) > 0 && (await chips())[0] === "Imports");
    await clickLine(1);
    await regions.until("a second click on the imports' first line folds them again", async () => (await rowHeight(3)) === 0 && (await chips())[0] === "Imports · folded");
    await outline.getByRole("button", { name: "Types · 4 · folded" }).click();
    await regions.until("a click on Types in the outline opens the types", async () => (await rowHeight(14)) > 0 && (await chips())[2] === "Types · 4");
    await regions.pageFrame().evaluate((ts) => {
      const name = [...document.querySelector(`article[data-path="${ts}"] diffs-container`).shadowRoot.querySelectorAll('[data-line="47"] [data-char]')].find((token) => token.textContent === "storageKey");
      name.scrollIntoView({ block: "center" });
    }, ts);
    const nameBox = await regions.pageFrame().evaluate((ts) => {
      const name = [...document.querySelector(`article[data-path="${ts}"] diffs-container`).shadowRoot.querySelectorAll('[data-line="47"] [data-char]')].find((token) => token.textContent === "storageKey");
      const box = name.getBoundingClientRect();
      return { x: box.x + box.width / 2, y: box.y + box.height / 2 };
    }, ts);
    await regions.tab.mouse.click(regionsFrame.x + nameBox.x, regionsFrame.y + nameBox.y);
    const picked = outline.getByRole("status");
    await picked.getByText("used at", { exact: false }).waitFor();
    if ((await regions.pageFrame().evaluate(() => CSS.highlights.get("wooper-helper-picked")?.size ?? 0)) !== 5) throw new Error("A click on storageKey did not highlight its definition and its four uses.");
    const said = await picked.textContent();
    if (!said.startsWith("storageKey defined at 29 · used at ")) throw new Error(`The picked function's line says ${JSON.stringify(said)}.`);
    const links = await picked.getByRole("button").allTextContents();
    if (links.join() !== "29,34,47,51,142,Clear (Esc)") throw new Error(`The picked function links ${links.join(", ")}.`);
    if ((await outline.getByRole("button", { name: "storageKey · 4 uses" }).getAttribute("aria-pressed")) !== "true") throw new Error("The outline doesn't show storageKey as picked.");
    // A link goes to its line: the Diff's target, which highlights it.
    await picked.getByRole("button", { name: "142" }).click();
    await regions.until("the link to line 142 targets that line", () =>
      regions.pageFrame().evaluate(
        (ts) => [...document.querySelector(`article[data-path="${ts}"] diffs-container`).shadowRoot.querySelectorAll("style")].some((style) => style.textContent.includes('[data-line="142"]')),
        ts,
      ),
    );
    await regions.tab.keyboard.press("Escape");
    await regions.until("Esc clears the picked function", async () => (await outline.getByRole("status").count()) === 0);
    await regions.until("Esc clears the picked function's highlight", () =>
      regions.pageFrame().evaluate(() => (CSS.highlights.get("wooper-helper-picked")?.size ?? 0) === 0),
    );
    await regions.tab.keyboard.press("Meta+f");
    const regionsFind = regions.frame.getByRole("textbox", { name: "Find in this review" });
    await regionsFind.waitFor();
    await regions.tab.keyboard.type("app/scope");
    await regions.until("⌘F opens the folded imports to show the match", async () => (await rowHeight(3)) > 0 && (await chips())[0] === "Imports");
    // Once, though the folded line is in the diff's rows too: the find bar skips the rows a fold hides.
    const found = await regions.frame.getByRole("search", { name: "Find in this review" }).getByRole("status").textContent();
    if (found !== "1 of 1") throw new Error(`⌘F found ${found}, not 1 of 1.`);
    console.log("ok: a TypeScript file's imports fold and open with a click on their first line, an outline name opens its fold, its functions named most are underlined, a click on a name picks it and lists where it is named with links, Esc clears it, and ⌘F opens a fold to show a match");

    {
      // Reviewing's queue: a mouse drag by a waiting row's handle shows a line where the row goes and
      // moves it there, with wooper queue move; Alt+↑ moves the focused row up and keeps the focus on
      // it; the running review has no handle; each handle is a 24px target or larger.
      const queue = await open();
      await queue.tab.goto(`${origin}/host/index.html?reviews=queue`);
      const reviewing = queue.frame.getByRole("list", { name: "Reviewing" });
      await reviewing.getByText("PR 152").waitFor();
      const titles = () => reviewing.locator(".w-row-title").allTextContents();
      const handle = (pr) => reviewing.getByRole("button", { name: `Reorder PR ${pr}`, exact: true });
      if ((await reviewing.getByRole("button", { name: /^Reorder / }).count()) !== 4) throw new Error("Reviewing doesn't give each of its 4 waiting rows, and none else, a handle.");
      await reviewing.locator('[data-row="queued:example-org/widgets#160"]').scrollIntoViewIfNeeded();
      const handleBox = await handle(152).boundingBox();
      if (!(handleBox.width >= 24 && handleBox.height >= 24)) throw new Error(`A queue handle is ${handleBox.width}x${handleBox.height} px, under 24x24.`);
      const firstBox = await reviewing.locator('[data-row="queued:example-org/widgets#150"]').boundingBox();
      await queue.tab.mouse.move(handleBox.x + handleBox.width / 2, handleBox.y + handleBox.height / 2);
      await queue.tab.mouse.down();
      await queue.tab.mouse.move(handleBox.x + handleBox.width / 2, firstBox.y + 4, { steps: 6 });
      const dropLine = await queue.pageFrame().evaluate(() => {
        const target = document.querySelector('[data-drop="before"]');
        const style = target && getComputedStyle(target, "::before");
        return target ? { row: target.getAttribute("data-row"), height: style.height } : { dragging: document.querySelector("[data-dragging]")?.getAttribute("data-row") ?? null };
      });
      if (dropLine?.row !== "queued:example-org/widgets#150" || dropLine.height !== "2px") throw new Error(`Mid-drag the drop line is ${JSON.stringify(dropLine)}, not a 2px line before PR 150.`);
      await queue.tab.mouse.up();
      const dragged = ["PR 152", "PR 150", "PR 151", "PR 160"];
      await queue.until("the drag moves PR 152 to the top of its round", async () => JSON.stringify((await titles()).slice(-4)) === JSON.stringify(dragged));
      const moves = await queue.tab.evaluate(() => window.wooperHost.calls("queue-move"));
      if (JSON.stringify(moves) !== JSON.stringify([["example-org/widgets#152", "--before", "example-org/widgets#150", "--json"]])) throw new Error(`The drag called queue-move with ${JSON.stringify(moves)}.`);
      await reviewing.locator('[data-row="queued:example-org/widgets#151"] .w-row-open').focus();
      await queue.tab.keyboard.press("Alt+ArrowUp");
      await queue.until("Alt+↑ moves PR 151 above PR 150", async () => JSON.stringify((await titles()).slice(-4)) === JSON.stringify(["PR 152", "PR 151", "PR 150", "PR 160"]));
      const focusedRow = await queue.pageFrame().evaluate(() => document.activeElement?.closest("[data-row]")?.getAttribute("data-row"));
      if (focusedRow !== "queued:example-org/widgets#151") throw new Error(`After Alt+↑ the focus is on ${focusedRow}, not PR 151's row.`);
      // The next round's PR 160 drags up into the running round's queue, before PR 150.
      const nextBox = await handle(160).boundingBox();
      const targetBox = await reviewing.locator('[data-row="queued:example-org/widgets#150"]').boundingBox();
      await queue.tab.mouse.move(nextBox.x + nextBox.width / 2, nextBox.y + nextBox.height / 2);
      await queue.tab.mouse.down();
      await queue.tab.mouse.move(nextBox.x + nextBox.width / 2, targetBox.y + 2, { steps: 6 });
      const pullLine = await queue.pageFrame().evaluate(() => document.querySelector('[data-drop="before"]')?.getAttribute("data-row") ?? null);
      if (pullLine !== "queued:example-org/widgets#150") throw new Error(`Mid-drag of PR 160 the drop line is before ${pullLine}, not PR 150.`);
      await queue.tab.mouse.up();
      await queue.until("the drag pulls PR 160 into the running round, before PR 150", async () => JSON.stringify((await titles()).slice(-4)) === JSON.stringify(["PR 152", "PR 151", "PR 160", "PR 150"]));
      const pulled = (await queue.tab.evaluate(() => window.wooperHost.calls("queue-move"))).at(-1);
      if (JSON.stringify(pulled) !== JSON.stringify(["example-org/widgets#160", "--before", "example-org/widgets#150", "--json"])) throw new Error(`The drag of PR 160 called queue-move with ${JSON.stringify(pulled)}.`);
      await queue.tab.close();
      console.log("ok: a waiting row drags by its 24px handle with a drop line, Alt+↑ moves it keeping the focus, and the next round's row drags up into the running round, in WebKit");
    }

    // The Diff is as dense as GitHub's: 18px code rows, a gap's row of unchanged lines one code row
    // tall, and its buttons, the hidden lines' and a draft comment's, still 24px targets.
    const dense = await open({ width: 1440, height: 900 });
    await dense.tab.goto(`${origin}/host/index.html?patch=hunks&review=${REVIEW.run}`);
    await dense.drawn();
    const sizes = await dense.pageFrame().evaluate(() => {
      const root = document.querySelector("diffs-container").shadowRoot;
      const heights = (selector, from = root) => [...from.querySelectorAll(selector)].map((element) => element.getBoundingClientRect().height);
      return {
        row: Math.min(...heights("[data-line]")),
        gap: heights("[data-separator=line-info]")[0],
        buttons: Math.min(...heights(".more-lines-button, diffs-container .w-thread .pt-button", document)),
      };
    });
    if (sizes.row !== 18 || sizes.gap !== 18 || !(sizes.buttons >= 24)) throw new Error(`The Diff's rows, gap rows, and smallest button are ${sizes.row}, ${sizes.gap}, and ${sizes.buttons} px tall, not 18, 18, and at least 24.`);
    console.log("ok: the Diff draws 18px code rows and gap rows, with 24px buttons for hidden lines and draft comments");

    // In both themes, small quiet text, in --s-text-muted, and the Diff's gap rows ("12 unmodified
    // lines"), keep at least 4.5:1 contrast on whatever they sit on: the walkthrough with every section open, Places to look and its draft comments among
    // them, the Diff's file list and draft comments, and Settings. A draft comment that doesn't post,
    // left out by the user or by Wooper, has its own background, and every card's text, included or
    // not, keeps 4.5:1 on its card, with the author line lighter than what the comment says.
    /** The page's texts in --s-text-muted and its draft comment cards, with each one's contrast. */
    const contrasts = (tab) =>
      tab.pageFrame().evaluate(() => {
        // A CSS color as sRGB and alpha, through a canvas, so oklch reads the same as any other color.
        const context = Object.assign(document.createElement("canvas"), { width: 1, height: 1 }).getContext("2d", { willReadFrequently: true });
        const rgba = (color) => {
          context.clearRect(0, 0, 1, 1);
          context.fillStyle = color;
          context.fillRect(0, 0, 1, 1);
          return [...context.getImageData(0, 0, 1, 1).data].map((v, i) => (i < 3 ? v : v / 255));
        };
        const over = (top, under) => [0, 1, 2].map((i) => top[i] * top[3] + under[i] * (1 - top[3])).concat(1);
        const luminance = (color) => {
          const [r, g, b] = color.slice(0, 3).map((v) => (v / 255 <= 0.04045 ? v / 255 / 12.92 : ((v / 255 + 0.055) / 1.055) ** 2.4));
          return 0.2126 * r + 0.7152 * g + 0.0722 * b;
        };
        // What an element's text is drawn on: its and its ancestors' backgrounds up to the first solid
        // one, see-through ones laid over it, all over the theme's background.
        // An element's parent, or the host of the shadow root it is in, as a diff's rows are.
        const up = (at) => at.parentElement ?? at.getRootNode().host ?? null;
        const ground = (element) => {
          const layers = [];
          for (let at = element; at; at = up(at)) {
            const color = rgba(getComputedStyle(at).backgroundColor);
            if (color[3] > 0) layers.unshift(color);
            if (color[3] === 1) break;
          }
          return layers.reduce((under, layer) => over(layer, under), rgba(getComputedStyle(document.documentElement).getPropertyValue("--s-background")));
        };
        const contrast = (element) => {
          const back = ground(element);
          let opacity = 1;
          for (let at = element; at; at = up(at)) opacity *= Number(getComputedStyle(at).opacity);
          const ink = rgba(getComputedStyle(element).color);
          const [a, b] = [luminance(over([...ink.slice(0, 3), ink[3] * opacity], back)), luminance(back)];
          return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
        };
        // An element's color as WebKit computes it from --s-text-muted.
        const probe = document.body.appendChild(Object.assign(document.createElement("span"), { style: "color: var(--s-text-muted)" }));
        const muted = getComputedStyle(probe).color;
        probe.remove();
        const quiet = [...document.body.querySelectorAll("*")]
          .filter((element) => {
            const box = element.getBoundingClientRect();
            const own = [...element.childNodes].some((node) => node.nodeType === Node.TEXT_NODE && node.textContent.trim());
            return own && box.width > 1 && box.height > 1 && getComputedStyle(element).color === muted;
          })
          .map((element) => ({ what: `${element.tagName.toLowerCase()}.${[...element.classList].join(".")} "${element.textContent.trim().slice(0, 40)}"`, contrast: contrast(element) }));
        const cards = [...document.querySelectorAll(".w-thread")].map((card) => {
          const texts = [...card.querySelectorAll(".w-thread-meta, .w-thread-summary, .w-thread-title, .w-hint, .w-thread-body p")];
          const meta = card.querySelector(".w-thread-meta");
          const body = card.querySelector(".w-thread-body p");
          return {
            place: card.getAttribute("aria-label"),
            included: card.dataset.included === "yes",
            background: getComputedStyle(card).backgroundColor,
            texts: texts.length,
            contrast: Math.min(...texts.map(contrast)),
            quieter: !meta || !body || contrast(meta) < contrast(body),
          };
        });
        // Each diff's "12 unmodified lines", inside the diff's shadow root.
        const inShadows = (root) => [...root.querySelectorAll("*")].flatMap((element) => (element.shadowRoot ? [...element.shadowRoot.querySelectorAll("[data-unmodified-lines]"), ...inShadows(element.shadowRoot)] : []));
        const gaps = inShadows(document)
          .filter((element) => element.getBoundingClientRect().width > 1)
          .map((element) => ({ what: `"${element.textContent.trim()}"`, contrast: contrast(element) }));
        return { quiet, cards, gaps };
      });
    for (const theme of ["dark", "light"]) {
      const shaded = await open({ width: 1440, height: 900 });
      await shaded.tab.goto(`${origin}/host/index.html?review=${WALKTHROUGH_RUN}&drafts=left-out&theme=${theme}`);
      await shaded.frame.getByRole("navigation", { name: "Walkthrough" }).waitFor();
      await shaded.frame.locator('[data-part] > h3 > button[aria-expanded="false"]').evaluateAll((folds) => folds.forEach((fold) => fold.click()));
      await shaded.frame.locator(".place-evidence").first().waitFor();
      const walkthrough = await contrasts(shaded);
      await shaded.frame.getByRole("button", { name: "Diff", exact: true }).click();
      await shaded.frame.locator(".w-thread-folded").waitFor();
      await shaded.frame.locator(".w-thread-left-out").waitFor();
      await shaded.frame.locator(".w-file-counts").first().waitFor();
      const diff = await contrasts(shaded);
      await shaded.tab.goto(`${origin}/host/index.html?route=/settings&theme=${theme}`);
      // A search, so the count and the words it marks in muted hints are measured too.
      await shaded.frame.getByRole("searchbox", { name: "Search settings" }).fill("review");
      await shaded.frame.locator(".w-hint mark").first().waitFor();
      const settings = await contrasts(shaded);
      // REVIEW's diff hides unchanged lines behind gap rows, which WALKTHROUGH_RUN's are too short for.
      await shaded.tab.goto(`${origin}/host/index.html?review=${REVIEW.run}&theme=${theme}`);
      await shaded.pageFrame().waitForFunction(() => {
        const inShadows = (root) => [...root.querySelectorAll("*")].flatMap((element) => (element.shadowRoot ? [...element.shadowRoot.querySelectorAll("[data-unmodified-lines]"), ...inShadows(element.shadowRoot)] : []));
        return inShadows(document).some((element) => element.getBoundingClientRect().width > 1);
      });
      const gapped = await contrasts(shaded);
      if (!settings.quiet.some((text) => text.what.startsWith("mark.")) || !settings.quiet.some((text) => text.what.includes("pt-settings-search-count")))
        throw new Error(`The ${theme} Settings measured no search count or marked word in --s-text-muted.`);
      await shaded.tab.close();
      const quiet = [...walkthrough.quiet, ...diff.quiet, ...settings.quiet];
      if (walkthrough.quiet.length < 10 || diff.quiet.length < 10 || settings.quiet.length === 0)
        throw new Error(`The ${theme} walkthrough, Diff, and Settings show ${walkthrough.quiet.length}, ${diff.quiet.length}, and ${settings.quiet.length} texts in --s-text-muted, not at least 10, 10, and 1.`);
      const gaps = [...walkthrough.gaps, ...diff.gaps, ...gapped.gaps];
      if (gaps.length === 0) throw new Error(`The ${theme} walkthrough and Diff show no gap row saying how many unmodified lines it hides.`);
      const faint = [...quiet, ...gaps].filter((text) => !(text.contrast >= 4.5));
      if (faint.length > 0)
        throw new Error(`In the ${theme} theme ${faint.length} texts in --s-text-muted have under 4.5:1 contrast, such as ${faint.slice(0, 3).map((text) => `${text.what} at ${text.contrast.toFixed(2)}:1`).join(", ")}.`);
      const cards = [...walkthrough.cards, ...diff.cards];
      const included = diff.cards.filter((card) => card.included);
      const leftOut = diff.cards.filter((card) => !card.included);
      if (included.length === 0 || leftOut.length < 2 || walkthrough.cards.length === 0)
        throw new Error(`The ${theme} Diff shows ${included.length} included and ${leftOut.length} left-out draft comments and the walkthrough ${walkthrough.cards.length}, not at least 1, 2, and 1.`);
      for (const card of leftOut) if (included.some((other) => other.background === card.background)) throw new Error(`In the ${theme} theme the left-out ${card.place} has the included cards' background, ${card.background}.`);
      for (const card of cards) {
        if (card.texts === 0 || !(card.contrast >= 4.5)) throw new Error(`In the ${theme} theme the ${card.included ? "included" : "left-out"} ${card.place}'s text has ${card.contrast.toFixed(2)}:1 contrast on its background, under 4.5:1.`);
        if (!card.quieter) throw new Error(`In the ${theme} theme the ${card.place}'s author line has as much contrast as what it says.`);
      }
      const least = (list) => Math.min(...list.map((item) => item.contrast)).toFixed(2);
      console.log(`ok: in the ${theme} theme ${quiet.length} texts in --s-text-muted are at least ${least(quiet)}:1 on their backgrounds, the diffs' gap rows at least ${least(gaps)}:1, draft comments at least ${least(cards)}:1, and left-out ones have their own background`);
    }

    // In a pane as narrow as Prompting Time's plugin pane often is, the tabs fold to the rail on a
    // list too, so the header's buttons and each row's ⋯ stay inside the pane; the Ask panel covers
    // the review rather than squeezing it to a strip; and the Diff shows one column of code.
    {
      const pane = await open({ width: 480, height: 700 });
      await pane.tab.goto(`${origin}/host/index.html`);
      await pane.frame.getByText(REVIEW.title).first().waitFor();
      await pane.frame.getByRole("button", { name: /^Wooper/, expanded: false }).waitFor();
      const outside = await pane.pageFrame().evaluate(() =>
        [...document.querySelectorAll(".w-tab-header button, [aria-label^='Actions for']")]
          .filter((button) => button.getBoundingClientRect().right > document.documentElement.clientWidth + 0.5)
          .map((button) => button.getAttribute("aria-label") ?? button.textContent),
      );
      if (outside.length > 0) throw new Error(`In a 480-pixel pane ${outside.length} of the list's buttons end past its right edge, such as ${outside.slice(0, 3).join(", ")}.`);
      await pane.tab.goto(`${origin}/host/index.html?review=${WALKTHROUGH_RUN}`);
      await pane.frame.locator(".ask-rail").click();
      const ask = pane.frame.getByRole("complementary", { name: "Ask about this PR" });
      await ask.waitFor();
      const [panel, body] = await Promise.all([ask.boundingBox(), pane.frame.locator(".w-page-body").boundingBox()]);
      if (Math.abs(panel.x - body.x) > 1 || Math.abs(panel.width - body.width) > 1)
        throw new Error(`In a 480-pixel pane the Ask panel spans ${panel.x}–${panel.x + panel.width} of the review's ${body.x}–${body.x + body.width}, not all of it.`);
      // The panel covers the review, so it doesn't offer to select text in it.
      const hint = ask.locator(".ask-select-hint");
      if ((await hint.count()) !== 1 || (await hint.isVisible()))
        throw new Error("In a 480-pixel pane the Ask panel covers the review but still says to select text in it and press A.");
      await pane.frame.getByRole("button", { name: "Fold the Ask panel" }).click();
      // The walkthrough's scroller ends above the folded Decide button, so the button covers none of its text or buttons.
      const [scroller, corner] = await Promise.all([pane.frame.locator(".walk-scroll").boundingBox(), pane.frame.locator(".decide-corner").boundingBox()]);
      if (scroller.y + scroller.height > corner.y + 0.5)
        throw new Error(`In a 480-pixel pane the walkthrough scrolls down to ${scroller.y + scroller.height}, under the Decide button, which starts at ${corner.y}.`);
      await pane.frame.getByRole("button", { name: "Diff", exact: true }).click();
      await pane.frame.getByRole("group", { name: "Diff layout" }).getByRole("button", { name: "Unified", pressed: true }).waitFor();
      await pane.tab.close();
      console.log("ok: in a 480-pixel pane the list's buttons stay inside it, the Ask panel covers the review without its hint to select text in it, the walkthrough ends above the Decide button, and the Diff is unified");
    }

    // In Prompting Time's plugin pane at 440 and 360 pixels: ⌘F's find bar stays inside the pane; the
    // review's header keeps to a few rows, with Park and Remove in its ⋯ menu; the walkthrough
    // navigator's and the Ask panel's rails join the tabs' one rail; and a stack's panel covers the
    // review rather than squeezing it to a strip.
    for (const width of [440, 360]) {
      const pane = await open({ width, height: 800 });
      await pane.tab.goto(`${origin}/host/index.html?reviews=stack&review=${WALKTHROUGH_RUN}`);
      await pane.frame.getByRole("region", { name: "Verdict" }).waitFor();
      await pane.frame.getByRole("button", { name: "More actions for this review" }).waitFor();
      const chrome = await pane.pageFrame().evaluate(() => ({
        header: document.querySelector(".w-review-header").getBoundingClientRect().height,
        rails: [...document.querySelectorAll(".w-rails > button, .w-rails .walk-rail, .w-rails .ask-rail")].length,
        strays: document.querySelectorAll(".walkthrough > .walk-nav .walk-rail, .w-page-body > .ask-rail").length,
      }));
      if (chrome.header > 170) throw new Error(`At ${width} pixels the review's header is ${chrome.header} pixels tall, over 170.`);
      if (chrome.rails !== 3 || chrome.strays !== 0)
        throw new Error(`At ${width} pixels the page's rail holds ${chrome.rails} of the tabs', the walkthrough's, and the Ask panel's rails, and ${chrome.strays} stay beside the review.`);
      await pane.frame.getByRole("region", { name: "Verdict" }).click();
      await pane.tab.keyboard.press("Meta+f");
      await pane.frame.getByRole("textbox", { name: "Find in this review" }).waitFor();
      await pane.tab.keyboard.type("policy");
      const bar = await pane.frame.getByRole("search", { name: "Find in this review" }).boundingBox();
      if (bar.x < 0 || bar.x + bar.width > width + 0.5) throw new Error(`At ${width} pixels the find bar spans ${bar.x}–${bar.x + bar.width}, outside the pane.`);
      await pane.tab.keyboard.press("Escape");
      await pane.frame.getByRole("button", { name: /^Stack ·/ }).click();
      const [panel, main] = await Promise.all([pane.frame.locator(".stack-panel").boundingBox(), pane.frame.locator(".w-main").boundingBox()]);
      if (Math.abs(panel.x - main.x) > 1 || Math.abs(panel.width - main.width) > 1)
        throw new Error(`At ${width} pixels the stack's panel spans ${panel.x}–${panel.x + panel.width} of the review's ${main.x}–${main.x + main.width}, not all of it.`);
      await pane.tab.close();
    }
    console.log("ok: at 440 and 360 pixels the find bar stays inside the pane, the review's header keeps to a few rows with a ⋯ menu, the side columns' rails join the tabs' rail, and a stack's panel covers the review");

    // At the Ask panel's narrowest, 320 pixels, an Ask conversation's composer row keeps its level
    // chip, its longest "Full, in the review's sandbox", the context ring, the model picker, and Send
    // side by side inside the composer, none over another.
    {
      const pane = await open({ width: 320, height: 800 });
      await pane.tab.goto(`${origin}/host/index.html?asks=provider&review=${NAME_RUN}`);
      await pane.frame.locator(".ask-rail").click();
      await pane.frame.getByText(/^Other conversations/).click();
      await pane.frame.getByRole("button", { name: /Who calls ValidateName/ }).click();
      await pane.frame.getByRole("button", { name: /^Agent: / }).waitFor();
      const row = await pane.pageFrame().evaluate(() => {
        const composer = document.querySelector(".ask-chat .sc-composer-box");
        const box = (selector) => composer.querySelector(selector).getBoundingClientRect();
        const parts = [
          ["the level chip", box(".sc-composer-toolbar .sc-composer-chip")],
          ["the context ring", box(".sc-context-ring")],
          ["the model picker", box(".sc-agent-picker-compact > button")],
          ["Send", box(".sc-composer-send")],
        ];
        const edge = composer.getBoundingClientRect();
        const bad = parts.filter(([, b], i) => b.width < 1 || b.left < edge.left - 0.5 || b.right > edge.right + 0.5 || (i > 0 && b.left < parts[i - 1][1].right - 0.5));
        return bad.map(([name, b]) => `${name} at ${Math.round(b.left)}–${Math.round(b.right)}`);
      });
      if (row.length > 0) throw new Error(`At 320 pixels an Ask conversation's composer row overlaps or overflows: ${row.join(", ")}.`);
      await pane.tab.close();
      console.log("ok: at 320 pixels an Ask conversation's composer keeps its level chip, ring, picker, and Send side by side inside it");
    }

    // Each details line, a list row's and a review header's, keeps to one line at 440 and 320 pixels
    // wide: a part that doesn't fit drops out whole, with its " · ", none shows cut off, and the cloud
    // of a review that ran on CoreWeave stays on its word's line.
    for (const width of [440, 320]) {
      const narrow = await open({ width, height: 800 });
      /** The details lines shown, each with its height in parts' heights, the parts it shows cut off, and its marks' heights. */
      const lines = () =>
        narrow.pageFrame().evaluate(() =>
          [...document.querySelectorAll(".w-details")]
            .filter((line) => line.getBoundingClientRect().width > 0 && line.children.length > 0)
            .map((line) => {
              const box = line.getBoundingClientRect();
              const parts = [...line.children].map((part) => part.getBoundingClientRect());
              const shown = parts.filter((part) => part.top < box.bottom - 0.5);
              return {
                text: line.textContent.slice(0, 60),
                lines: box.height / parts[0].height,
                cut: shown.filter((part) => part.right > box.right + 0.5).length,
                marks: [...line.querySelectorAll(".w-mark")].map((mark) => mark.getBoundingClientRect().height / parts[0].height),
              };
            }),
        );
      const check = async (where) => {
        const found = await lines();
        if (found.length === 0) throw new Error(`At ${width} pixels ${where} shows no details line.`);
        const bad = found.filter((line) => line.lines > 1.05 || line.cut > 0 || line.marks.some((mark) => mark > 1.05));
        if (bad.length > 0) throw new Error(`At ${width} pixels ${where} has details lines that wrap or show a part cut off: ${JSON.stringify(bad.slice(0, 3))}.`);
        if (!found.some((line) => line.marks.length > 0)) throw new Error(`At ${width} pixels ${where} marks no review as run on CoreWeave.`);
      };
      await narrow.tab.goto(`${origin}/host/index.html?reviews=local`);
      await narrow.frame.getByText("search-v2 · local work").first().waitFor();
      await check("the list");
      await narrow.tab.goto(`${origin}/host/index.html?reviews=local&review=${NAME_RUN}`);
      await narrow.frame.getByRole("heading", { level: 1, name: "search-v2 · local work" }).waitFor();
      await narrow.until("the header marks the review as run on CoreWeave", () => narrow.frame.getByText("Ran on CoreWeave").first().isVisible());
      await check("a local review's header");
      await narrow.tab.close();
    }
    console.log("ok: at 440 and 320 pixels each details line, a row's and a header's, keeps to one line, drops what doesn't fit whole, and keeps the cloud with its word");

    // The header's PR link sits in its clipped details line, so its focus ring, reached with ⌥Tab as
    // WebKit reaches links, lies inside every box that clips it.
    {
      const header = await open();
      await header.tab.goto(`${origin}/host/index.html?review=${REVIEW.run}`);
      await header.frame.locator(".w-pr-link").waitFor();
      const focused = () => header.pageFrame().evaluate(() => document.activeElement?.matches(".w-pr-link:focus-visible") ?? false);
      for (let tries = 0; tries < 20 && !(await focused()); tries++) await header.tab.keyboard.press("Alt+Tab");
      if (!(await focused())) throw new Error("⌥Tab never reached the header's PR link.");
      const cut = await header.pageFrame().evaluate(() => {
        const link = document.querySelector(".w-pr-link");
        const style = getComputedStyle(link);
        const box = link.getBoundingClientRect();
        const out = parseFloat(style.outlineWidth) + parseFloat(style.outlineOffset);
        const ring = { left: box.left - out, right: box.right + out, top: box.top - out, bottom: box.bottom + out };
        const clips = [];
        for (let at = link.parentElement; at; at = at.parentElement) {
          if (getComputedStyle(at).overflow === "visible") continue;
          const clip = at.getBoundingClientRect();
          const past = Math.max(clip.left - ring.left, ring.right - clip.right, clip.top - ring.top, ring.bottom - clip.bottom);
          if (past > 0.5) clips.push(`${at.className || at.tagName} by ${past.toFixed(1)} px`);
        }
        return style.outlineStyle === "none" ? ["the ring, which has no outline"] : clips;
      });
      if (cut.length > 0) throw new Error(`The header's PR link's focus ring is cut off: ${cut.join(", ")}.`);
      await header.tab.close();
      console.log("ok: the header's PR link shows its whole focus ring inside its one-line details line");
    }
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
