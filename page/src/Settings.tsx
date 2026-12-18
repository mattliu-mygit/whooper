import { createMemo, createSignal, createUniqueId, flush, For, onSettled, Show } from "solid-js";
import {
  Button,
  Checkbox,
  fieldKey,
  formValue,
  Highlight,
  leafFields,
  NumberField,
  searchSettingFields,
  Select,
  SettingsSearch,
  SettingsSearchNotes,
  Textarea,
  TextField,
  valueAt,
  type FormValue,
  type LeafField,
  type SettingField,
} from "solid-ditto";
import { FIELDS, LEAVES, problems, toSave, type Settings } from "./settingsForm";
import type { PageStore } from "./store";
import { TabHeader } from "./TabHeader";

/** The next round's time, "3:45 PM", with its day, "Mon 10:00 AM", when it isn't today. */
function roundTime(iso: string, now = new Date()): string {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return iso;
  const today = date.toDateString() === now.toDateString();
  return date.toLocaleString([], { ...(today ? {} : { weekday: "short" }), hour: "numeric", minute: "2-digit" });
}
const optionLabel = (option: string) => option.charAt(0).toUpperCase() + option.slice(1);

/**
 * When saved settings take effect, from what changed. Nothing restarts: whooper-run reads [schedule]
 * each time it sets the next round, and whooper-round, whooper-poll, whooper-review, and whooper-ask
 * read the config as each starts, so a run that already started keeps the old settings.
 */
export function appliesWhen(changes: Settings, nextRound: string | null): string {
  const parts: string[] = [];
  if (changes.schedule)
    parts.push(nextRound ? `The round already set for ${roundTime(nextRound)} still starts then; the new schedule times the rounds after it.` : "The new schedule times the next round whooper-run sets.");
  const review = (changes.review ?? {}) as Record<string, unknown>;
  const { local_parallel: local, provider_parallel: provider, ...reviewRest } = review;
  if (changes.poll || changes.agents || Object.keys(reviewRest).length > 0)
    parts.push("Each poll and review that starts from now on uses the new settings; one already running keeps the old ones.");
  if (changes.ai) parts.push("Each review, question, poll, and rewrite that starts from now on runs on the AI you chose; one already running keeps its AI.");
  if (local !== undefined) parts.push(`The next round on this Mac runs up to ${local} reviews at once; a round already running keeps its number.`);
  if (provider !== undefined) parts.push(`The next round on a provider runs up to ${provider} reviews at once; a round already running keeps its number.`);
  if (changes.ask) parts.push("The next question you ask uses the new time limit.");
  return ["Saved.", ...parts].join(" ");
}

/**
 * The Settings tab at /settings: the settings schemas/settings.json describes, read with the manifest's
 * get-settings action and saved with save-settings, the two Prompting Time's settings form calls, so
 * both edit the same config.toml lines and Prompting Time's check for each AI's CLI follows the AI
 * settings.
 * Each field shows why its value would be refused as it changes, and Save sends only the changed
 * settings once none is refused. whooper-settings set checks them again and refuses with its reason.
 * After a save, the tab says when the change applies.
 * The search box above the fields shows only the settings that match, as VS Code's settings editor
 * does. Searching only hides fields: edits to hidden ones stay in the draft and Save sends them, and
 * a line says how many the search hides. A field the search hides that would be refused shows its
 * title and reason beside that line, with a Show button that clears the search and focuses the field.
 */
export function SettingsTab(props: { store: PageStore }) {
  const store = props.store;
  const [saved, setSaved] = createSignal<Settings | null>(null);
  const [loadError, setLoadError] = createSignal<string | null>(null);
  const [draft, setDraft] = createSignal<Readonly<Record<string, FormValue>>>({});
  const [saving, setSaving] = createSignal(false);
  const [refusal, setRefusal] = createSignal<string | null>(null);
  const [note, setNote] = createSignal<string | null>(null);
  const [query, setQuery] = createSignal("");
  let disposed = false;

  const value = (field: LeafField) => draft()[fieldKey(field)] ?? formValue(field, valueAt(saved(), field.path));
  const errors = createMemo(() => (saved() ? problems(saved()!, value) : {}));
  const changes = createMemo(() => (saved() ? toSave(saved()!, draft()) : {}));
  const dirty = () => Object.keys(changes()).length > 0;
  const refused = () => Object.keys(errors()).length > 0;
  const found = createMemo(() => searchSettingFields(FIELDS, query()));
  const shown = createMemo(() => new Set(leafFields(found().fields).map(fieldKey)));
  // Edits the search hides; a draft value equal to the saved one is no change, so it isn't counted.
  const hiddenEdits = () => {
    const settings = saved();
    if (!settings) return 0;
    return Object.entries(draft()).filter(([key, value]) => !shown().has(key) && Object.keys(toSave(settings, { [key]: value })).length > 0).length;
  };
  // The first field the search hides that would be refused, so Save is off for a reason the page doesn't show.
  const hiddenProblem = createMemo(() => LEAVES.find((field) => errors()[fieldKey(field)] !== undefined && !shown().has(fieldKey(field))) ?? null);
  let form: HTMLFormElement | undefined;
  function reveal(field: LeafField) {
    setQuery("");
    flush();
    const key = fieldKey(field);
    const control = [...(form?.querySelectorAll<HTMLElement>("[data-setting]") ?? [])].find((control) => control.dataset.setting === key);
    // A group of checkboxes, such as Days, focuses its first.
    (control?.matches("fieldset") ? control.querySelector("input") : control)?.focus();
  }

  async function load() {
    setLoadError(null);
    try {
      const settings = await store.readSettings();
      if (!disposed) setSaved(settings);
    } catch (e) {
      if (!disposed) setLoadError((e as Error).message);
    }
  }

  async function save(event: SubmitEvent) {
    event.preventDefault();
    if (!dirty() || refused() || saving()) return;
    const sent = changes();
    setSaving(true);
    setRefusal(null);
    setNote(null);
    try {
      await store.saveSettings(sent);
      // Show what whooper-settings saved, which may read differently than what the form sent.
      const settings = await store.readSettings();
      if (disposed) return;
      setSaved(settings);
      setDraft({});
      setNote(appliesWhen(sent, store.state.status?.next_round ?? null));
    } catch (e) {
      if (!disposed) setRefusal((e as Error).message);
    } finally {
      if (!disposed) setSaving(false);
    }
  }

  function change(field: LeafField, next: FormValue) {
    setDraft({ ...draft(), [fieldKey(field)]: next });
    setNote(null);
  }

  onSettled(() => {
    void load();
    return () => {
      disposed = true;
    };
  });

  return (
    <>
      <TabHeader store={store} title="Settings" words="Whooper's config.toml" />
      <form ref={form} class="w-tab-body w-settings" aria-label="Whooper settings" aria-busy={saving() ? "true" : "false"} novalidate onSubmit={(event) => void save(event)}>
        <Show
          when={saved()}
          fallback={
            <Show when={loadError()} fallback={<p class="w-empty" role="status">Reading the settings…</p>}>
              {(error) => (
                <div class="w-error" role="alert">
                  <p>Whooper could not print its settings: {error()}</p>
                  <Button onClick={() => void load()}>Read settings again</Button>
                </div>
              )}
            </Show>
          }
        >
          {/* Enter in the box only searches; in a form it would otherwise press Save. */}
          <div class="w-settings-search" onKeyDown={(event) => event.key === "Enter" && event.target instanceof HTMLInputElement && event.target.type === "search" && event.preventDefault()}>
            <SettingsSearch value={query()} onInput={setQuery} count={found().count} total={found().total} />
            <SettingsSearchNotes query={query()} count={found().count} hiddenEdits={hiddenEdits()} onClear={() => setQuery("")} />
            <Show when={hiddenProblem()}>
              {(field) => (
                <p class="pt-settings-search-note">
                  <span class="pt-field-error">
                    {field().title}: {errors()[fieldKey(field())]}
                  </span>
                  <Button onClick={() => reveal(field())}>Show</Button>
                </p>
              )}
            </Show>
          </div>
          <FieldList fields={found().fields} words={found().words} value={value} errors={errors()} onChange={change} disabled={saving()} />
          <div class="w-save-bar">
            <div class="w-save-text">
              <Show
                when={refusal()}
                fallback={
                  <p class="w-hint" role="status">
                    {note() ?? "Save checks the settings and writes only the ones you changed. Nothing restarts: each round, poll, review, and question that starts after the save uses them."}
                  </p>
                }
              >
                {(text) => (
                  <p class="w-error w-refusal" role="alert">
                    {text()}
                  </p>
                )}
              </Show>
            </div>
            <Button
              disabled={!dirty() || saving()}
              onClick={() => {
                setDraft({});
                setRefusal(null);
              }}
            >
              Revert
            </Button>
            <Button type="submit" variant="primary" disabled={!dirty() || refused() || saving()}>
              {saving() ? "Saving…" : "Save"}
            </Button>
          </div>
        </Show>
      </form>
    </>
  );
}

interface FieldProps {
  /** The search's words, which each field's title and description marks. */
  words: readonly string[];
  value: (field: LeafField) => FormValue;
  errors: Record<string, string>;
  onChange(field: LeafField, value: FormValue): void;
  disabled: boolean;
}

/**
 * Fields in order, keyed by path: the search draws each group it prunes as a new object, and keying
 * by path keeps a field drawn, with its focus and caret, as the query changes around it.
 */
function FieldList(props: FieldProps & { fields: readonly SettingField[] }) {
  return (
    <For each={props.fields} keyed={(field) => field.path.join(".")}>
      {(field) => <FieldView field={field()} words={props.words} value={props.value} errors={props.errors} onChange={props.onChange} disabled={props.disabled} />}
    </For>
  );
}

/**
 * One field with why its value would be refused, or a group of fields as a fieldset with its title as
 * the legend. A path keeps its kind, so the kind is read once; a group's fields change with the search.
 * The search's words are marked in each title and description: legends, labels, and hints.
 */
function FieldView(props: FieldProps & { field: SettingField }) {
  const field = props.field;
  const hint = field.description ?? undefined;
  const error = () => (field.kind === "group" ? undefined : props.errors[fieldKey(field)]);
  switch (field.kind) {
    case "group":
      return (
        <fieldset class="w-settings-group">
          <legend>
            <Highlight text={field.title} words={props.words} />
          </legend>
          <Show when={hint}>
            {(text) => (
              <p class="w-hint">
                <Highlight text={text()} words={props.words} />
              </p>
            )}
          </Show>
          <FieldList fields={props.field.kind === "group" ? props.field.fields : []} words={props.words} value={props.value} errors={props.errors} onChange={props.onChange} disabled={props.disabled} />
        </fieldset>
      );
    case "integer":
    case "number":
      return (
        <NumberField
          data-setting={fieldKey(field)}
          label={<Highlight text={field.title} words={props.words} />}
          unit={field.unit ?? undefined}
          hint={hint ? <Highlight text={hint} words={props.words} /> : undefined}
          error={error()}
          min={field.minimum ?? undefined}
          step={field.kind === "integer" ? 1 : "any"}
          value={props.value(field) as string}
          disabled={props.disabled}
          onInput={(event) => props.onChange(field, event.currentTarget.value)}
        />
      );
    case "text":
      return (
        <TextField data-setting={fieldKey(field)} label={<Highlight text={field.title} words={props.words} />} hint={hint ? <Highlight text={hint} words={props.words} /> : undefined} error={error()} value={props.value(field) as string} disabled={props.disabled} onInput={(event) => props.onChange(field, event.currentTarget.value)} />
      );
    case "choice": {
      // An unset choice shows as unset rather than as the first option, which would read as chosen.
      const options = () => [
        ...(props.value(field) === "" ? [{ value: "", label: "Not set" }] : []),
        ...field.options.map((option) => ({ value: option, label: optionLabel(option) })),
      ];
      return (
        <Select data-setting={fieldKey(field)} label={<Highlight text={field.title} words={props.words} />} hint={hint ? <Highlight text={hint} words={props.words} /> : undefined} error={error()} options={options()} value={props.value(field) as string} disabled={props.disabled} onChange={(event) => props.onChange(field, event.currentTarget.value)} />
      );
    }
    case "choices":
      return (
        <fieldset class="w-settings-choices" data-setting={fieldKey(field)} aria-invalid={error() ? "true" : undefined}>
          <legend>
            <Highlight text={field.title} words={props.words} />
          </legend>
          <div class="w-settings-choice-row">
            <For each={field.options}>
              {(option) => (
                <Checkbox
                  label={optionLabel(option)}
                  checked={(props.value(field) as string[]).includes(option)}
                  disabled={props.disabled}
                  onChange={(event) => {
                    const chosen = props.value(field) as string[];
                    props.onChange(field, event.currentTarget.checked ? [...chosen, option] : chosen.filter((item) => item !== option));
                  }}
                />
              )}
            </For>
          </div>
          <Show when={hint}>
            {(text) => (
              <p class="w-hint">
                <Highlight text={text()} words={props.words} />
              </p>
            )}
          </Show>
          <Show when={error()}>{(text) => <p class="w-error">{text()}</p>}</Show>
        </fieldset>
      );
    case "switch":
      return (
        <div class="w-settings-switch">
          <Checkbox
            data-setting={fieldKey(field)}
            label={<Highlight text={field.title} words={props.words} />}
            checked={props.value(field) === true}
            disabled={props.disabled}
            onChange={(event) => props.onChange(field, event.currentTarget.checked)}
          />
          <Show when={hint}>
            {(text) => (
              <p class="w-hint">
                <Highlight text={text()} words={props.words} />
              </p>
            )}
          </Show>
        </div>
      );
    case "list": {
      const id = createUniqueId();
      return (
        <div class="w-settings-list">
          <label class="w-settings-label" for={id}>
            <Highlight text={field.title} words={props.words} />
          </label>
          <Textarea
            id={id}
            data-setting={fieldKey(field)}
            label={field.title}
            rows={3}
            grow
            value={props.value(field) as string}
            disabled={props.disabled}
            aria-describedby={`${id}-hint`}
            onInput={(event) => props.onChange(field, event.currentTarget.value)}
          />
          <p id={`${id}-hint`} class="w-hint">
            One per line.
            <Show when={hint}>
              {(text) => (
                <>
                  {" "}
                  <Highlight text={text()} words={props.words} />
                </>
              )}
            </Show>
          </p>
        </div>
      );
    }
  }
}
