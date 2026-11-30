import { createFakeHost } from "../src/fakeHost";
import { longFlow, manyReviews, RETRY_RUN, retryOverview, stackedReviews } from "../src/fixtures";

// Shows the page as Prompting Time will: in an iframe sandboxed to scripts only, so the page has an
// opaque origin and talks to this window through postMessage alone, here with the fake host. As in
// Prompting Time, a route opens at once: ?route=/past, ?route=/reviews/<run id>, or ?route=/causes/<cause id>
// names it, ?review=<run id> is short for the second, and without either the Reviews tab at / opens.
// ?reviews=many lists 92 invented reviews instead, to see the lists full; none of them opens, since the
// fake host has records only for its own eight; ?reviews=stacks lists the same with two stacks among them. ?slow=request,round holds each named action's calls for a
// minute, to see what the page says while a slow call runs, such as "Finding the stack…". ?flow=long gives
// the retry review calls with long names and labels, to see each stay in its box.
const frame = document.createElement("iframe");
frame.title = "Whooper";
frame.sandbox.add("allow-scripts");
frame.src = "/index.html";
document.body.append(frame);

const query = new URLSearchParams(location.search);
const host = createFakeHost((message) => frame.contentWindow?.postMessage(message, "*"), {
  confirmSubmit: (text) => window.confirm(text),
  openUrl: (url) => window.open(url, "_blank", "noopener"),
  openOnReady: query.get("route") ?? (query.has("review") ? `/reviews/${query.get("review")}` : "/"),
  shown: query.get("flow") === "long" ? { [RETRY_RUN]: { overview: { ...retryOverview(), flow: longFlow() } } } : undefined,
  status: query.get("reviews") === "many" ? manyReviews() : query.get("reviews") === "stacks" ? stackedReviews() : undefined,
  wait: (action) => ((query.get("slow") ?? "").split(",").includes(action) ? new Promise((resolve) => setTimeout(resolve, 60_000)) : undefined),
});
window.addEventListener("message", (event) => {
  if (event.source === frame.contentWindow) host.receive(event.data);
});
