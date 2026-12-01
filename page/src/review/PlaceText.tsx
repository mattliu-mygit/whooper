import { Show } from "solid-js";
import type { Overview } from "../protocol";
import { FirstSentence, Inline } from "../text";

type Place = Overview["places"][number];

/**
 * What a place to look says, under its title: what this part of the PR does, what could go wrong,
 * and what to check, each on a line of its own. A review from before those three has a reason
 * instead, under its line on what the code does when it has one; `whole` shows all of the reason,
 * and otherwise its first sentence shows with the rest behind more.
 */
export function PlaceText(props: { place: Place; whole?: boolean }) {
  const parts = () => {
    const { does, risk, check } = props.place;
    return does !== undefined && risk !== undefined && check !== undefined ? { does, risk, check } : null;
  };
  return (
    <Show
      when={parts()}
      fallback={
        <>
          <Show when={props.place.context}>{(context) => <p class="place-context"><Inline text={context()} /></p>}</Show>
          <p class="place-reason">
            <Show when={props.whole} fallback={<FirstSentence text={props.place.reason ?? ""} />}>
              <Inline text={props.place.reason ?? ""} />
            </Show>
          </p>
        </>
      }
    >
      {(parts) => (
        <>
          <p class="place-context place-does"><Inline text={parts().does} /></p>
          <p class="place-risk"><span class="place-part">Risk</span> <Inline text={parts().risk} /></p>
          <p class="place-check"><span class="place-part">Check</span> <Inline text={parts().check} /></p>
        </>
      )}
    </Show>
  );
}
