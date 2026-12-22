// The checkbox group: native checkboxes in a <fieldset> with its <legend>,
// as the radio group's. Tab moves from box to box, and Space checks the focused one. The
// description and the error are tied to the fieldset by aria-describedby. `id` is the first box's,
// so a link to it focuses the group.

import type { Choice } from './select.tsx';
import { Notes, describedBy } from './field.tsx';

export interface CheckboxGroupProps {
  readonly id: string;
  readonly legend: string;
  readonly values: readonly string[];
  readonly choices: readonly Choice[];
  readonly onChange?: (values: string[]) => void;
  readonly description?: string | undefined;
  readonly error?: string | undefined;
  readonly disabled?: boolean;
  /** Its test id: its `id` unless named here. */
  readonly testId?: string;
  /** Each box's test id, with its value as `data-value`. */
  readonly choiceTestId?: string;
}

export function CheckboxGroup({ id, legend, values, choices, onChange, description, error, disabled = false, testId = id, choiceTestId }: CheckboxGroupProps) {
  const notes = `${id}-group`;
  return (
    <fieldset
      class="ds-radio-group"
      disabled={disabled}
      data-testid={testId}
      aria-describedby={describedBy(notes, description, error)}
      aria-invalid={error !== undefined ? 'true' : undefined}
    >
      <legend>{legend}</legend>
      <div class="ds-radios">
        {choices.map((choice, k) => {
          const boxId = k === 0 ? id : `${id}-${k}`;
          return (
            <label key={choice.value} class="ds-radio" for={boxId}>
              <input
                id={boxId}
                type="checkbox"
                value={choice.value}
                checked={values.includes(choice.value)}
                data-testid={choiceTestId}
                data-value={choice.value}
                onChange={(e) => {
                  const on = (e.currentTarget as HTMLInputElement).checked;
                  // In the choices' order, whatever the clicks'.
                  onChange?.(choices.map((c) => c.value).filter((v) => (v === choice.value ? on : values.includes(v))));
                }}
              />
              <span>{choice.label}</span>
            </label>
          );
        })}
      </div>
      <Notes id={notes} description={description} error={error} />
    </fieldset>
  );
}
