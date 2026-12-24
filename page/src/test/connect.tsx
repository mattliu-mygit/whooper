import { onSettled } from "solid-js";
import type { HostLink } from "solid-ditto/plugin-page";
import { App } from "../App";
import { createFakeWhooper, type FakeHostOptions } from "../fakeHost";
import { createPageStore } from "../store";
import { render } from "./render";

/** link with messages going both ways a microtask later, as postMessage delivers them after the
 * sender goes on. Messages are copied as they are sent, as postMessage copies them. */
export function inMicrotasks(link: HostLink): HostLink {
  return {
    post: (message) => {
      const copy = structuredClone(message);
      queueMicrotask(() => link.post(copy));
    },
    listen: (receive) => link.listen((data) => queueMicrotask(() => receive(data))),
  };
}

/** Renders the page wired to the fake host, with messages going both ways in a microtask. */
export function renderWithFakeHost(options: FakeHostOptions = {}) {
  const host = createFakeWhooper(options);
  render(() => {
    const store = createPageStore(inMicrotasks(host.link));
    onSettled(() => {
      void store.ready();
      return store.dispose;
    });
    return <App store={store} />;
  });
  return host;
}
