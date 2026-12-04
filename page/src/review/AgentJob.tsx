import { createSignal, For, Show } from "solid-js";

const message = (error: unknown) => (error instanceof Error ? error.message : String(error));

/** The most of the agent's steps the line shows, newest last. */
const STEPS_SHOWN = 3;

/** A record of a job an agent runs on a finished review, as whooper show reads it. */
interface JobRecord {
  status: string;
  steps?: string[];
  error?: string;
}

/**
 * A quiet line that runs one of Whooper's agent jobs on the open review, such as whooper
 * rewrite-places or whooper explain: a start button while `offer` holds; while the job runs, what it
 * does with the agent's last few steps, such as "Reading places.patch", and Stop; once it ends, the
 * line it printed, or why it failed or stopped. The review is read again as the job's record and the
 * overview change, which shows its result above or around the line.
 */
export function AgentJob(props: {
  /** The outer element's class, such as places-rewrite. */
  class: string;
  record: JobRecord | null;
  /** The record's status while the agent works, such as rewriting. */
  working: string;
  offer: boolean;
  startLabel: string;
  workingText: string;
  queuedText: string;
  /** What a failure's words follow, such as "Couldn't rewrite the places". */
  failedText: string;
  stoppedText: string;
  interruptedText: string;
  /** What the record of a finished job says, when it says anything worth a line. */
  doneLine?: () => string | null;
  /** The command's name, which the record's words drop from a refusal's, such as whooper-explain. */
  tag: string;
  start: () => Promise<string>;
  stop: () => Promise<string>;
}) {
  // From the click until the job's record says it runs.
  const [starting, setStarting] = createSignal(false);
  const [said, setSaid] = createSignal<{ text?: string; failed?: string } | null>(null);
  const running = () => starting() || props.record?.status === props.working || props.record?.status === "queued";
  const steps = () => (props.record?.status === props.working ? (props.record?.steps ?? []).slice(-STEPS_SHOWN) : []);
  /** What the record says of a job that ended without its result, or with a line worth showing. */
  const ended = () => {
    const now = props.record;
    if (!now) return null;
    if (now.status === "failed") return `${props.failedText}: ${now.error ?? "the agent gave no answer."}`;
    if (now.status === "stopped") return props.stoppedText;
    if (now.status === "interrupted") return props.interruptedText;
    return props.doneLine?.() ?? null;
  };
  async function start() {
    setSaid(null);
    setStarting(true);
    try {
      setSaid({ text: await props.start() });
    } catch (e) {
      // The job saved why in its record, which the review's read shows; a refusal before it saved one
      // says why here.
      setSaid({ failed: message(e) });
    } finally {
      setStarting(false);
    }
  }
  async function stop() {
    try {
      await props.stop();
      // The record says stopped now, before the job's own call returns.
      setStarting(false);
    } catch (e) {
      setSaid({ failed: message(e) });
    }
  }
  const failedWords = () => {
    const failed = said()?.failed;
    // The record's words win over the command's, which name the command.
    return failed && !ended() ? failed.replace(new RegExp(`^${props.tag}: `), "") : null;
  };
  return (
    <Show when={props.offer || running() || said()}>
      <div class={props.class}>
        <Show
          when={running()}
          fallback={
            <>
              <Show when={props.offer}>
                <button type="button" class={`walk-link ${props.class}-start`} onClick={() => void start()}>
                  {props.startLabel}
                </button>
              </Show>
              <Show when={said()?.text && !ended()}>
                <p class="agent-job-line" role="status">{said()!.text}</p>
              </Show>
              <Show when={ended()}>{(words) => <p class="agent-job-line" role="status">{words()}</p>}</Show>
              <Show when={failedWords()}>{(words) => <p class="agent-job-line w-error-lines" role="alert">{props.failedText}: {words()}</p>}</Show>
            </>
          }
        >
          <div class="agent-job-line" role="status" aria-busy="true">
            <span>{props.record?.status === "queued" ? props.queuedText : props.workingText}</span>
            <button type="button" class="walk-link" onClick={() => void stop()}>
              Stop
            </button>
          </div>
          <Show when={steps().length > 0}>
            <ul class="agent-job-steps" aria-label="What the agent did so far">
              <For each={steps()}>{(step) => <li>{step}</li>}</For>
            </ul>
          </Show>
        </Show>
      </div>
    </Show>
  );
}
