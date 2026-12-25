import { createFakeWooper } from "../src/fakeHost";
import { approvalReviews, askChats, localReviews, HUNKS_PATCH, NAME_RUN, longFlow, manyReviews, MEDIA_DESCRIPTION, MEDIA_DESCRIPTION_HTML, mediaDescriptionImages, ownStack, queuedReviews, REGIONS_PATCH, RETRY_RUN, retryExplainer, retryLeftOut, retryOverview, retryOverviewWithExtras, stackedReviews, widgetsStack, wrapFlow } from "../src/fixtures";

// Shows the page as Prompting Time will: in an iframe sandboxed to scripts only, so the page has an
// opaque origin and talks to this window through postMessage alone, here with the fake host. As in
// Prompting Time, a route opens at once: ?route=/past, ?route=/reviews/<run id>, or ?route=/causes/<cause id>
// names it, ?review=<run id> is short for the second, and without either the Reviews tab at / opens.
// ?reviews=many lists 92 invented reviews instead, to see the lists full; none of them opens, since the
// fake host has records only for its own eight; ?reviews=stacks lists the same with two stacks among them, and ?reviews=stack the fake's own widgets reviews as one stack of five, which open. ?slow=request,round holds each named action's calls for a
// minute, to see what the page says while a slow call runs, such as "Finding the stack…", and ?slow=post
// holds a confirmed submit's post, to see its row say "Sending…". ?flow=long gives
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
// which the rest of its walkthrough marks; without it, the section shows the review's older summary.
// ?drafts=left-out gives the retry review a draft comment of each kind: included, left out by the
// user, and left out by Wooper.
// ?reviews=approval runs the names review (NAME_RUN) with its agent waiting on a call Devin's smart
// mode asks about, a long command with Devin's options, to see Approve, Reject, and Guide wrap.
// ?reviews=local lists the names review (NAME_RUN) as a review of local work, in Your local work.
// ?reviews=queue lists the fake's own reviews with four that wait to start in Reviewing, three in the
// running round's queue and one for the next round, to drag in the queue.
// ?submitted=on shows review 101 and the retry review as submitted, an approval with a message and a
// comment without one, to edit the approval's message on GitHub and add a comment on the PR for the
// other, which window.confirm stands in for.
// ?asks=on gives the names review (NAME_RUN) two Ask conversations on this Mac, a question on Claude
// Code whose context is 61% full and a swarm agent's, to see their composers' picker, ring, and chip;
// ?asks=provider the same on Devin in the review's sandbox.
// ?theme=dark or ?theme=light sets the theme, as Prompting Time's would. Explain this code answers
// with PARSE_LIMIT_EXPLANATION for parseLimit; add ?slow=explain-code to see it explaining.
// What Explain this code says of a function: of parseLimit in ?patch=regions's handler.go, an
// explanation as wooper explain-code writes one, with a caller the diff shows and one it doesn't.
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
frame.title = "Wooper";
frame.sandbox.add("allow-scripts");
frame.src = "/index.html";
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
const host = createFakeWooper({
  confirmSubmit: (text) => window.confirm(text),
  confirmEdit: (text) => window.confirm(text),
  confirmComment: (text) => window.confirm(text),
  confirmApproval: (text) => window.confirm(text),
  confirmDecision: (text) => window.confirm(text),
  openUrl: (url) => window.open(url, "_blank", "noopener"),
  theme: query.get("theme") === "light" || query.get("theme") === "dark" ? (query.get("theme") as "light" | "dark") : undefined,
  openOnReady: query.get("route") ?? (query.has("review") ? `/reviews/${query.get("review")}` : "/"),
  shown: {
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
    ...(query.get("asks") === "on" || query.get("asks") === "provider" ? { [NAME_RUN]: { chats: askChats(NAME_RUN, query.get("asks") === "on" ? "mac" : "provider") } } : {}),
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
  status: ({ many: manyReviews, stacks: stackedReviews, stack: ownStack, queue: queuedReviews, approval: () => approvalReviews(), local: localReviews } as Record<string, (() => ReturnType<typeof manyReviews>) | undefined>)[query.get("reviews") ?? ""]?.(),
  refuse: (action, args) =>
    query.get("lines") === "gone" && action === "show-review" && args.includes("--file")
      ? `wooper-show: can't load more lines: commit ${args[0] === "20310727T010246Z-101" ? "4012ccf3a9d1" : "5e8f1a2b3c4d"} is not in the local copy of example-org/widgets`
      : null,
  answer: () => (query.get("answer") === "table" ? TABLE_ANSWER : undefined) as string,
  codeExplanation: (path, name) => (name === "parseLimit" ? PARSE_LIMIT_EXPLANATION : { ...PARSE_LIMIT_EXPLANATION, does: `Runs \`${name}\` in \`${path.split("/").at(-1)}\` for its caller.`, callers: [] }),
  // ?slow=post holds wooper-submit's post for a minute once the user confirmed, to see the list's
  // "Sending…" row while it posts.
  post: () => ((query.get("slow") ?? "").split(",").includes("post") ? new Promise((resolve) => setTimeout(resolve, 60_000)) : undefined),
  wait: (action) => {
    if ((query.get("slow") ?? "").split(",").includes(action)) return new Promise((resolve) => setTimeout(resolve, 60_000));
    return undefined;
  },
});
host.link.listen((message) => frame.contentWindow?.postMessage(message, "*"));
window.addEventListener("message", (event) => {
  if (event.source === frame.contentWindow) host.link.post(event.data);
});
// For check:webkit, which changes a review's drafts as a terminal would while the user types.
Object.assign(window, { wooperHost: host });
