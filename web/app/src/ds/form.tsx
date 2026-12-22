// The form: `<form novalidate>` (the server validates), its fields, and a
// submit that is the design system's button, busy while saving.
//
// - When there are errors, a summary is above the fields: `role="alert"`, `tabindex="-1"`, its
//   heading "There is 1 problem" / "There are N problems", and a link per error to its field
//   (`href="#ID"`), which focuses the field. An error with no field is a line without a link.
// - The focus goes to the summary each time errors arrive (`errorsSeq` changes).
// - Each field shows its own error (the field's `error`, with aria-invalid and aria-describedby).

import type { ComponentChildren } from 'preact';
import { useEffect, useRef } from 'preact/hooks';

import { t } from '../messages/index.ts';
import { Button } from './button.tsx';

export interface FormError {
  /** The field's id, or null for an error no field shows. */
  readonly field: string | null;
  readonly text: string;
}

export interface FormProps {
  readonly id: string;
  readonly errors: readonly FormError[];
  /** Changes each time a new set of errors arrives: the focus goes to the summary. */
  readonly errorsSeq?: number;
  readonly onSubmit: () => void;
  readonly submit: string;
  readonly busy?: boolean;
  /** No submit button (a read-only form). */
  readonly noSubmit?: boolean;
  readonly testId?: string;
  readonly submitTestId?: string;
  readonly summaryTestId?: string;
  /** More buttons after the submit (Cancel, Delete). */
  readonly actions?: ComponentChildren;
  readonly children: ComponentChildren;
}

/** Focuses the control `id` names (a link of the summary). */
export function focusField(id: string): void {
  const target = document.getElementById(id);
  if (target === null) return;
  target.focus();
  target.scrollIntoView?.({ block: 'center' });
}

export function Form({ id, errors, errorsSeq = 0, onSubmit, submit, busy = false, noSubmit = false, testId, submitTestId, summaryTestId, actions, children }: FormProps) {
  const summary = useRef<HTMLDivElement>(null);
  useEffect(() => {
    // Not on the first render: a form shown with errors (the gallery's) leaves the focus alone.
    if (errorsSeq > 0 && errors.length > 0) summary.current?.focus();
  }, [errorsSeq]);
  const heading = `${id}-summary-heading`;
  return (
    <form
      id={id}
      class="ds-form"
      noValidate
      data-testid={testId}
      onSubmit={(e) => {
        e.preventDefault();
        if (!busy) onSubmit();
      }}
    >
      {errors.length > 0 && (
        <div ref={summary} class="ds-summary" role="alert" tabIndex={-1} aria-labelledby={heading} data-testid={summaryTestId}>
          <h2 id={heading}>{t('form.summary', { count: errors.length })}</h2>
          <ul>
            {errors.map((error, k) => (
              <li key={k}>
                {error.field === null ? (
                  error.text
                ) : (
                  <a
                    href={`#${error.field}`}
                    data-testid={`${error.field}-error-link`}
                    onClick={(e) => {
                      e.preventDefault();
                      focusField(error.field ?? '');
                    }}
                  >
                    {error.text}
                  </a>
                )}
              </li>
            ))}
          </ul>
        </div>
      )}
      {children}
      <div class="ds-form-actions">
        {!noSubmit && (
          <Button type="submit" variant="primary" busy={busy} testId={submitTestId ?? `${id}-submit`}>
            {submit}
          </Button>
        )}
        {actions}
      </div>
    </form>
  );
}
