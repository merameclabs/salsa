// The select: a native <select> with its visible <label for>, and the
// field's description and error (aria-describedby, aria-invalid).

import { Notes, describedBy } from './field.tsx';

export interface Choice {
  readonly value: string;
  readonly label: string;
}

export interface SelectProps {
  readonly id: string;
  readonly label: string;
  readonly value: string;
  readonly choices: readonly Choice[];
  readonly onChange?: (value: string) => void;
  readonly description?: string | undefined;
  readonly error?: string | undefined;
  readonly disabled?: boolean;
  readonly required?: boolean;
  /** Its test id: its `id` unless named here. */
  readonly testId?: string;
}

export function Select({ id, label, value, choices, onChange, description, error, disabled = false, required = false, testId = id }: SelectProps) {
  return (
    <div class="ds-field">
      <label for={id}>{label}</label>
      <select
        id={id}
        value={value}
        disabled={disabled}
        aria-required={required ? 'true' : undefined}
        aria-describedby={describedBy(id, description, error)}
        aria-invalid={error !== undefined ? 'true' : undefined}
        data-testid={testId}
        onChange={(e) => onChange?.((e.currentTarget as HTMLSelectElement).value)}
      >
        {choices.map((choice) => (
          <option key={choice.value} value={choice.value}>
            {choice.label}
          </option>
        ))}
      </select>
      <Notes id={id} description={description} error={error} />
    </div>
  );
}
