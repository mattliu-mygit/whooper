import "solid-ditto/styles.css";
import "./app.css";
import "./review/review.css";
import { onSettled } from "solid-js";
import { render } from "@solidjs/web";
import { configureHighlighter } from "solid-ditto";
import { parentLink } from "solid-ditto/plugin-page";
import { App } from "./App";
import { createPageStore } from "./store";

// Shiki's regular expressions run in Oniguruma compiled to WebAssembly, which Prompting Time's page
// policy allows ('wasm-unsafe-eval'): a file's first colours take a fraction of the JavaScript
// engine's time in WebKit. Where a policy refuses it, Ditto uses the JavaScript engine.
configureHighlighter({ engine: "wasm" });

render(() => {
  const store = createPageStore(parentLink());
  onSettled(() => {
    void store.ready();
    return store.dispose;
  });
  return <App store={store} />;
}, document.getElementById("root")!);
