// The field: an <input> with its visible
// <label for>; an optional description and an error, tied to it by aria-describedby; an error sets
// aria-invalid. Its types are text, search, number (`inputmode="numeric"`), email (a phone's
// keyboard with an @, and the browser's own email offered) and password
// (`autocomplete="new-password"`: a value typed here is never offered back). Nothing else is
// offered back unless `autocomplete` names what the field is (`name`, `username`). `required`
// says so with aria-required; the server checks it (the forms are `novalidate`). `compact` is a
// list's search box: a search icon and the label's words as its placeholder, the label itself for
// a screen reader alone.

import type { Ref } from 'preact';

import { Icon } from './icon.tsx';
import { search } from './icons.ts';

export interface FieldProps {
  readonly id: string;
  readonly label: string;
  /** Its accessible name, where a list has several with the same label: it holds the label's words. */
  readonly name?: string | undefined;
  readonly type?: 'text' | 'search' | 'number' | 'password' | 'date' | 'email';
  readonly value: string;
  readonly onInput?: (value: string) => void;
  readonly description?: string | undefined;
  readonly error?: string | undefined;
  /** The error's test id, and whether it is announced as it appears (`role="alert"`): for an error
   * the page finds itself, outside a submit's summary. */
  readonly errorTestId?: string | undefined;
  readonly errorAlert?: boolean;
  /** Notes of its own shown elsewhere (a row of filters' line under the row): their
   * ids, which aria-describedby names after its own. */
  readonly describedBy?: string | undefined;
  /** Its error is one of those notes: aria-invalid, with no error under it. */
  readonly invalid?: boolean;
  readonly disabled?: boolean;
  readonly readOnly?: boolean;
  readonly required?: boolean;
  /** The id of a <datalist> of suggestions. */
  readonly list?: string | undefined;
  /** What the browser may fill in (the HTML `autocomplete` token: `name`, `username`, `email`).
   * Unset, nothing is offered, but an email field's email. */
  readonly autocomplete?: string | undefined;
  /** An example of a value, shown while the field is empty. Never the only place something is said. */
  readonly placeholder?: string | undefined;
  /** A list's search box: one line, with a search icon, its label as the placeholder. */
  readonly compact?: boolean;
  /** Its test id: its `id` unless named here. */
  readonly testId?: string;
  readonly inputRef?: Ref<HTMLInputElement>;
}

/** The ids an input's aria-describedby names: its description's, then its error's. */
export function describedBy(id: string, description: unknown, error: unknown): string | undefined {
  const ids = [description !== undefined ? `${id}-description` : null, error !== undefined ? `${id}-error` : null].filter(Boolean);
  return ids.length === 0 ? undefined : ids.join(' ');
}

/** A control's description and error, under it. */
export function Notes({
  id,
  description,
  error,
  errorTestId,
  errorAlert = false,
}: {
  readonly id: string;
  readonly description?: string | undefined;
  readonly error?: string | undefined;
  readonly errorTestId?: string | undefined;
  readonly errorAlert?: boolean;
}) {
  return (
    <>
      {description !== undefined && (
        <p id={`${id}-description`} class="ds-description">
          {description}
        </p>
      )}
      {error !== undefined && (
        <p id={`${id}-error`} class="ds-error" role={errorAlert ? 'alert' : undefined} data-testid={errorTestId}>
          {error}
        </p>
      )}
    </>
  );
}

export function Field({
  id,
  label,
  name,
  type = 'text',
  value,
  onInput,
  description,
  error,
  errorTestId,
  errorAlert = false,
  describedBy: elsewhere,
  invalid = false,
  disabled = false,
  readOnly = false,
  required = false,
  list,
  autocomplete,
  placeholder,
  compact = false,
  testId = id,
  inputRef,
}: FieldProps) {
  const notes = [describedBy(id, description, error), elsewhere].filter(Boolean).join(' ');
  return (
    <div class={`ds-field${compact ? ' compact' : ''}`}>
      <label for={id} class={compact ? 'visually-hidden' : undefined}>
        {label}
      </label>
      {compact && <Icon icon={search} />}
      <input
        id={id}
        ref={inputRef ?? null}
        // Preact types an input by its type, one literal at a time.
        type={type as 'search'}
        inputMode={type === 'number' ? 'numeric' : type === 'email' ? 'email' : undefined}
        placeholder={placeholder ?? (compact ? label : undefined)}
        value={value}
        disabled={disabled}
        readOnly={readOnly}
        list={list}
        aria-label={name}
        aria-required={required ? 'true' : undefined}
        aria-describedby={notes === '' ? undefined : notes}
        aria-invalid={error !== undefined || invalid ? 'true' : undefined}
        data-testid={testId}
        autocomplete={autocomplete ?? (type === 'password' ? 'new-password' : type === 'email' ? 'email' : 'off')}
        spellcheck={false}
        onInput={(e) => onInput?.((e.currentTarget as HTMLInputElement).value)}
      />
      <Notes id={id} description={description} error={error} errorTestId={errorTestId} errorAlert={errorAlert} />
    </div>
  );
}

/** A multi-line field (Agents' access: the policy's text): a <textarea> with its visible <label for>,
 * and the field's description and error, as `Field` has them. Monospaced, with no spell check. */
export function TextArea({
  id,
  label,
  value,
  onInput,
  description,
  error,
  rows = 16,
  testId = id,
  inputRef,
  onKeyDown,
  errorAlert = false,
  disabled = false,
}: {
  readonly id: string;
  readonly label: string;
  readonly value: string;
  readonly onInput: (value: string) => void;
  readonly description?: string | undefined;
  readonly error?: string | undefined;
  readonly rows?: number;
  /** Its test id: its `id` unless named here. */
  readonly testId?: string;
  readonly inputRef?: Ref<HTMLTextAreaElement>;
  /** A key pressed in it, before it is typed (a chat's Enter that sends). */
  readonly onKeyDown?: (e: KeyboardEvent) => void;
  /** Its error is said at once (`role="alert"`): for a field whose error comes with no move of the
   * focus, as a chat box's Enter. */
  readonly errorAlert?: boolean;
  readonly disabled?: boolean;
}) {
  return (
    <div class="ds-field ds-field-wide">
      <label for={id}>{label}</label>
      <textarea
        id={id}
        ref={inputRef ?? null}
        rows={rows}
        value={value}
        disabled={disabled}
        aria-describedby={describedBy(id, description, error)}
        aria-invalid={error !== undefined ? 'true' : undefined}
        data-testid={testId}
        spellcheck={false}
        autocomplete="off"
        onInput={(e) => onInput((e.currentTarget as HTMLTextAreaElement).value)}
        onKeyDown={onKeyDown}
      />
      <Notes id={id} description={description} error={error} errorAlert={errorAlert} errorTestId={`${testId}-error`} />
    </div>
  );
}
