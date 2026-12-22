// The radio group: native radios in a <fieldset> with its <legend>. The
// browser gives the keys: Tab enters the group at the checked radio and leaves it, the arrow keys
// move the choice, and Space chooses the focused radio. The description and the error are tied to
// the fieldset by aria-describedby. `id` is the checked radio's, so a link to it (the form's error
// summary) focuses the choice.

import type { Choice } from './select.tsx';
import { Notes, describedBy } from './field.tsx';

export interface RadioGroupProps {
  readonly id: string;
  readonly legend: string;
  /** The radios' `name`, one per group on the page. */
  readonly name: string;
  readonly value: string;
  readonly choices: readonly Choice[];
  readonly onChange?: (value: string) => void;
  readonly description?: string | undefined;
  readonly error?: string | undefined;
  readonly disabled?: boolean;
  /** Its test id: its `id` unless named here. */
  readonly testId?: string;
  /** Each radio's test id: `${choiceTestId}-${value}`. */
  readonly choiceTestId?: string;
  /** The choices side by side in one box, the chosen one filled: for
   * a few short choices that switch what the form shows. */
  readonly segmented?: boolean;
}

export function RadioGroup({ id, legend, name, value, choices, onChange, description, error, disabled = false, testId = id, choiceTestId, segmented = false }: RadioGroupProps) {
  const notes = `${id}-group`;
  return (
    <fieldset
      class={`ds-radio-group${segmented ? ' segmented' : ''}`}
      disabled={disabled}
      data-testid={testId}
      aria-describedby={describedBy(notes, description, error)}
      aria-invalid={error !== undefined ? 'true' : undefined}
    >
      <legend>{legend}</legend>
      <div class="ds-radios">
        {choices.map((choice) => {
          const checked = choice.value === value;
          const radioId = checked ? id : `${id}-${choice.value}`;
          return (
            <label key={choice.value} class="ds-radio" for={radioId}>
              <input
                id={radioId}
                type="radio"
                name={name}
                value={choice.value}
                checked={checked}
                data-testid={choiceTestId === undefined ? undefined : `${choiceTestId}-${choice.value}`}
                onChange={(e) => {
                  if ((e.currentTarget as HTMLInputElement).checked) onChange?.(choice.value);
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
