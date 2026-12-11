import { createFakeHost } from "../src/fakeHost";
import type { Shown } from "../src/protocol";
import { NAME_RUN, HUNKS_PATCH, longFlow, manyReviews, MEDIA_DESCRIPTION, MEDIA_DESCRIPTION_HTML, mediaDescriptionImages, ownStack, queuedReviews, REGIONS_PATCH, RETRY_RUN, retryExplainer, retryLeftOut, retryOverview, retryOverviewWithExtras, stackedReviews, widgetsStack, wrapFlow } from "../src/fixtures";

// Shows the page as Prompting Time will: in an iframe sandboxed to scripts only, so the page has an
// opaque origin and talks to this window through postMessage alone, here with the fake host. As in
// Prompting Time, a route opens at once: ?route=/past, ?route=/reviews/<run id>, or ?route=/causes/<cause id>
// names it, ?review=<run id> is short for the second, and without either the Reviews tab at / opens.
// ?reviews=many lists 92 invented reviews instead, to see the lists full; none of them opens, since the
// fake host has records only for its own eight; ?reviews=stacks lists the same with two stacks among them, and ?reviews=stack the fake's own widgets reviews as one stack of five, which open. ?slow=request,round holds each named action's calls for a
// minute, to see what the page says while a slow call runs, such as "Finding the stack…". ?flow=long gives
// the retry review calls with long names and labels, to see each stay in its box, and ?flow=wrap calls
// whose labels are whole sentences, to see each wrap instead of being cut. ?answer=table answers
// every question in the Ask panel with a table and inline code, to see that neither breaks its words.
// ?patch=hunks gives review 101 a changed file with three hunks far apart, to see Show more lines
// between and around them, and ?lines=gone refuses to read those lines, as for a review whose commit
// the local clone no longer has. ?patch=regions gives it Go and TypeScript files, to see their regions:
// the outline above each file, folded imports and types, and the functions named most. ?description=media
// gives the retry review a description as GitHub draws it, with a badge, a screenshot, an image GitHub
// lost, and links to GitHub, elsewhere, and the repo.
// ?stack=map gives the retry review its stack of six, with a label and area for each PR, before and
// now, undo and can-break, and a way to check a gap; ?stack=chain the same with no areas and one PR
// without a label, so the map shows one chain. Add ?reviews=stack so a box opens the listed review.
// ?explainer=on gives the retry review an About this PR as reviews write it today, with three terms,
// which the rest of its walkthrough marks; without it, the section shows the review's older summary
// and offers Explain this PR, which the fake answers.
// ?drafts=left-out gives the retry review a draft comment of each kind: included, left out by the
// user, and left out by Whooper.
// ?reviews=queue lists the fake's own reviews with four that wait to start in Reviewing, three in the
// running round's queue and one for the next round, to drag in the queue.
// ?submitted=on shows review 101 and the retry review as submitted, an approval with a message and a
// comment without one, to edit the approval's message on GitHub and add a comment on the PR for the
// other, which window.confirm stands in for.
// ?theme=dark or ?theme=light sets the theme, as Prompting Time's would. Explain this code answers
// with PARSE_LIMIT_EXPLANATION for parseLimit; add ?slow=explain-code to see it explaining.
// What Explain this code says of a function: of parseLimit in ?patch=regions's handler.go, an
// explanation as whooper explain-code writes one, with a caller the diff shows and one it doesn't.
const PARSE_LIMIT_EXPLANATION = {
  does: "Reads `?limit=` from a list request and returns how many evaluations one page shows. With no `?limit=` it returns `defaultLimit`, 50.",
  changed: "Refuses a limit under 1 or over 200, `maxLimit`, with an error the caller sends back as 400, where it passed any number on. The PR says a client asking for 10,000 rows timed out the database.",
  callers: [
    { path: "internal/evaluations/handler.go", line: 54, name: "Handler.List", effect: "Answers 400 with \"limit must be 1 to 200\" for `?limit=500`, where it ran the query." },
    { path: "internal/evaluations/export.go", line: 31, name: "Handler.Export", effect: "Now fails an export asked for more than 200 rows, which the export page never sends." },
  ],
  questions: ["What does `?limit=0` return now, 400 or the default?", "Does any client send a limit over 200 today?"],
};
const query = new URLSearchParams(location.search);
const frame = document.createElement("iframe");
frame.title = "Whooper";
frame.sandbox.add("allow-scripts");
// PROTOTYPE: ?draft=A|B|C picks how an Ask answer becomes drafts placed on lines of the diff or in the
// review's message (src/review/answerDrafts.tsx); the page reads it from its own URL. It also gives the
// retry review (PR 131, with a message) and the names review (PR 133, without one) an answered question
// each, citing two files, and drafts each in a few seconds. ?drafting=fail makes drafting fail, to see
// the answer as written offered instead.
const DRAFT = query.get("draft");
frame.src = DRAFT ? `/index.html?draft=${encodeURIComponent(DRAFT)}` : "/index.html";
document.body.append(frame);
const flow = ({ long: longFlow, wrap: wrapFlow } as Record<string, (() => ReturnType<typeof longFlow>) | undefined>)[query.get("flow") ?? ""]?.();
const TABLE_ANSWER = [
  "The compatibility note covers both call sites. Run `grep -n \"compatibility extends through\" internal/projects/slug.go` to see them, or open `internal/projects/very/long/path/to/the/compatibility/shim/slug_compat_test.go`.",
  "",
  "| Line | File | What it does | Checked |",
  "| ---: | --- | --- | --- |",
  "| 54 | `internal/projects/slug.go` | Keeps the old slug for projects created before the change, so their bucket names stay the same | Yes |",
  "| 128 | `internal/projects/slug_test.go` | Covers a name with a trailing dash | No |",
  "| 7 | `go.mod` | Pins golang.org/x/text | Yes |",
  "",
  "Nothing else reads `slugify` after this PR.",
].join("\n");
// The start of the follow-up that drafts comments (DRAFT_PREFIX in src/review/answerDrafts.tsx).
const isDraftQuestion = (question: string) => question.startsWith("Draft my review comments from");
const DRAFT_ASKS = {
  [RETRY_RUN]: {
    question: "Does anything cap the delay between retries?",
    answer: [
      "No. `RetryPolicy::delay` doubles the wait on every attempt and nothing caps it, so the client's fifth try waits 4 s and a policy with more attempts grows fast.",
      "",
      "- `src/retry.rs:7` computes `250 * 2u64.pow(n)` with no `min`.",
      "- `src/client.rs:2` builds the policy with `attempts: 5` and no limit on the wait.",
      "- I added a test with `attempts: 12`: the last try waited 8.5 minutes, past the upload's 5-minute timeout in `src/client.rs:40`, so the upload fails before its last try runs.",
      "- `cargo test retry` passed, 4 tests; none checks a delay over 10 s.",
    ].join("\n"),
    // Three drafts: two on changed lines of two files, and one citing a line outside the diff, which
    // the page moves to the review message with a note.
    drafted: [
      "### src/retry.rs:7",
      "**issue:** Nothing caps this delay. With 12 attempts the last try waits 8.5 minutes, so the upload's 5-minute timeout fires first. Could `delay` take a max, say 60 s?",
      "",
      "### src/client.rs:2",
      "**question:** Should the client pass that max here once `RetryPolicy` has one? Five attempts wait 7.75 s in total today, which is fine, but nothing stops a bigger number.",
      "",
      "### src/client.rs:40",
      "A test that pins the longest wait would keep this from coming back. `cargo test retry` has none over 10 s.",
    ].join("\n"),
  },
  [NAME_RUN]: {
    question: "What happens to projects created before this change?",
    answer: [
      "They keep their buckets. `Create` checks the name only when a project is created, and nothing renames or re-checks existing projects.",
      "",
      "- `internal/projects/create.go:11` calls `ValidateName` before `newProject`; `Rename` doesn't call it.",
      "- `internal/projects/name.go:6` allows `a--b`, which bucket names allow too.",
      "- `go test ./internal/projects/...` passed, 12 tests, including `TestCreateKeepsOldSlug`.",
    ].join("\n"),
    drafted: [
      "### internal/projects/create.go:11",
      "**question:** Old projects skip this check, since only `Create` calls `ValidateName`. Is that on purpose? `TestCreateKeepsOldSlug` says yes, so a line in the description would help.",
      "",
      "### Review message",
      "Approving. Projects created before this change keep their buckets, and the tests cover it.",
    ].join("\n"),
  },
};
const draftShown: Record<string, Partial<Shown>> = DRAFT
  ? {
      [RETRY_RUN]: {
        asks: [{ id: 1, thread: 1, question: DRAFT_ASKS[RETRY_RUN].question, finding: null, status: "answered" as const, answer: DRAFT_ASKS[RETRY_RUN].answer, agent: "claude" }],
        drafts: { event: "COMMENT" as const, message: "Thanks for moving this to a policy. It reads much better than the loop.", findings: { "1": { included: true } } },
      },
      [NAME_RUN]: {
        asks: [{ id: 1, thread: 1, question: DRAFT_ASKS[NAME_RUN].question, finding: null, status: "answered" as const, answer: DRAFT_ASKS[NAME_RUN].answer, agent: "claude" }],
      },
    }
  : {};
// The run whose draft runs, which the fake's `answer` isn't told; `wait` sees it first.
const DRAFT_RUN = { current: "" };
const draftedFor = (run: string) =>
  DRAFT_ASKS[run as keyof typeof DRAFT_ASKS]?.drafted ?? "Thanks. One question before I approve: what happens when the retry budget runs out?";
const host = createFakeHost((message) => frame.contentWindow?.postMessage(message, "*"), {
  confirmSubmit: (text) => window.confirm(text),
  confirmEdit: (text) => window.confirm(text),
  confirmComment: (text) => window.confirm(text),
  openUrl: (url) => window.open(url, "_blank", "noopener"),
  theme: query.get("theme") === "light" || query.get("theme") === "dark" ? (query.get("theme") as "light" | "dark") : undefined,
  openOnReady: query.get("route") ?? (query.has("review") ? `/reviews/${query.get("review")}` : "/"),
  shown: {
    ...draftShown,
    ...(query.get("submitted") === "on"
      ? {
          "20310727T010246Z-101": { submitted: { status: "posted", request: { event: "APPROVE", body: "Looks good. The cache split reads well." }, response: { id: 7001, html_url: "https://github.com/example-org/widgets/pull/101#pullrequestreview-7001" } } },
          [RETRY_RUN]: { submitted: { status: "posted", request: { event: "COMMENT", body: "" }, response: { id: 7002, html_url: "https://github.com/example-org/widgets/pull/97#pullrequestreview-7002" } } },
        }
      : {}),
    ...(flow ? { [RETRY_RUN]: { overview: { ...retryOverview(), flow } } } : {}),
    ...(query.get("description") === "media"
      ? { [RETRY_RUN]: { description: MEDIA_DESCRIPTION, description_html: MEDIA_DESCRIPTION_HTML, description_images: mediaDescriptionImages() } }
      : {}),
    ...(query.get("patch") === "hunks" ? { "20310727T010246Z-101": { diff: HUNKS_PATCH } } : {}),
    ...(query.get("patch") === "regions" ? { "20310727T010246Z-101": { diff: REGIONS_PATCH } } : {}),
    ...(query.get("drafts") === "left-out" ? { [RETRY_RUN]: retryLeftOut() } : {}),
    ...(query.has("stack") ? { [RETRY_RUN]: { overview: retryOverviewWithExtras(query.get("stack") !== "chain"), stack: widgetsStack() } } : {}),
    ...(query.get("explainer") === "on"
      ? {
          [RETRY_RUN]: {
            overview: {
              ...(query.has("stack") ? retryOverviewWithExtras(query.get("stack") !== "chain") : retryOverview()),
              explainer: retryExplainer(),
            },
            ...(query.has("stack") ? { stack: widgetsStack() } : {}),
          },
        }
      : {}),
  },
  status: ({ many: manyReviews, stacks: stackedReviews, stack: ownStack, queue: queuedReviews } as Record<string, (() => ReturnType<typeof manyReviews>) | undefined>)[query.get("reviews") ?? ""]?.(),
  refuse: (action, args) =>
    query.get("lines") === "gone" && action === "show-review" && args.includes("--file")
      ? `whooper-show: can't load more lines: commit ${args[0] === "20310727T010246Z-101" ? "4012ccf3a9d1" : "5e8f1a2b3c4d"} is not in the local copy of example-org/widgets`
      : null,
  answer: (question) => (isDraftQuestion(question) ? draftedFor(DRAFT_RUN.current) : query.get("answer") === "table" ? TABLE_ANSWER : undefined) as string,
  askFails: (question) => (query.get("drafting") === "fail" && isDraftQuestion(question) ? "the agent's session ended: the API answered 529 Overloaded." : null),
  codeExplanation: (path, name) => (name === "parseLimit" ? PARSE_LIMIT_EXPLANATION : { ...PARSE_LIMIT_EXPLANATION, does: `Runs \`${name}\` in \`${path.split("/").at(-1)}\` for its caller.`, callers: [] }),
  wait: (action, args) => {
    if ((query.get("slow") ?? "").split(",").includes(action)) return new Promise((resolve) => setTimeout(resolve, 60_000));
    if (action === "ask" && args[1] && isDraftQuestion(args[1])) {
      DRAFT_RUN.current = args[0];
      return new Promise((resolve) => setTimeout(resolve, 5_000));
    }
    return undefined;
  },
});
window.addEventListener("message", (event) => {
  if (event.source === frame.contentWindow) host.receive(event.data);
});
// For check:webkit, which changes a review's drafts as a terminal would while the user types.
Object.assign(window, { whooperHost: host });

// PROTOTYPE: the switcher for ?draft, a small tab in the corner that opens on click and reloads the
// page on the chosen variant. It lives in this dev window, outside the page, so no build carries it.
const SWITCH = [
  ["A", "Tray in the Ask panel"],
  ["B", "Pending in the Diff"],
  ["C", "Tray, with pins in the Diff"],
] as const;
{
  const tab = document.createElement("div");
  tab.style.cssText =
    "position:fixed;left:8px;bottom:8px;z-index:10;font:12px/1.4 system-ui,sans-serif;color:#fff;background:#222;border:1px solid #555;border-radius:4px;";
  const toggle = document.createElement("button");
  toggle.type = "button";
  toggle.setAttribute("aria-expanded", "false");
  toggle.style.cssText = "all:unset;cursor:pointer;padding:4px 8px;display:block;";
  toggle.textContent = `Drafts from Ask: ${DRAFT ?? "off"} ▸`;
  const menu = document.createElement("ul");
  menu.hidden = true;
  menu.style.cssText = "list-style:none;margin:0;padding:4px 0;border-top:1px solid #555;";
  for (const [key, name] of [...SWITCH, ["", "Off: the page as it ships"]] as const) {
    const item = document.createElement("li");
    const link = document.createElement("a");
    const next = new URLSearchParams(location.search);
    if (key) next.set("draft", key);
    else next.delete("draft");
    link.href = `?${next}`;
    link.textContent = `${key || "–"} · ${name}${(DRAFT ?? "") === key ? " (shown)" : ""}`;
    link.style.cssText = "display:block;padding:2px 8px;color:#fff;text-decoration:none;";
    item.append(link);
    menu.append(item);
  }
  const show = (open: boolean) => {
    menu.hidden = !open;
    toggle.setAttribute("aria-expanded", String(open));
    toggle.textContent = `Drafts from Ask: ${DRAFT ?? "off"} ${open ? "▾" : "▸"}`;
  };
  toggle.addEventListener("click", () => show(menu.hidden));
  document.addEventListener("keydown", (e) => e.key === "Escape" && show(false));
  window.addEventListener("blur", () => show(false));
  tab.append(toggle, menu);
  document.body.append(tab);
}
