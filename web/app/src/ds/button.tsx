// The button: a native <button>. `disabled` is the native attribute; `busy`
// keeps the focus but ignores activation (aria-busy and aria-disabled).
// Its looks: `primary` for a view's one main action, `secondary` for the rest,
// `quiet` (no box until the pointer or the focus is on it) for what repeats in a row or a toolbar,
// and `danger` for what destroys; `small` in dense places; an `icon` before its text; and `iconOnly`,
// the icon alone, whose `label` is then its accessible name and its tooltip.
// A `submit` button submits its form, but not while busy. Outside its form (a dialog's
// buttons under its fields), `form` names it, so that Enter in a field presses it.

import type { ComponentChildren, Ref } from 'preact';

import { Icon } from './icon.tsx';
import type { Shapes } from './icons.ts';

export interface ButtonProps {
  readonly variant?: 'primary' | 'secondary' | 'quiet' | 'danger';
  readonly size?: 'small';
  /** An icon before the text, or alone with `iconOnly`. */
  readonly icon?: Shapes;
  /** The icon alone: `label` names the button, and is its tooltip. */
  readonly iconOnly?: boolean;
  /** `submit` submits its form (the design system's Form); `button` by default. */
  readonly type?: 'button' | 'submit';
  /** The id of the form a `submit` button submits, when it isn't inside it. */
  readonly form?: string;
  readonly disabled?: boolean;
  readonly busy?: boolean;
  readonly onClick?: () => void;
  readonly testId?: string | undefined;
  /** Its accessible name, when its text alone is ambiguous (Delete in a table's row): it begins
   * with the text it shows. */
  readonly label?: string;
  readonly buttonRef?: Ref<HTMLButtonElement>;
  readonly children?: ComponentChildren;
}

export function Button({ variant = 'secondary', size, icon, iconOnly = false, type = 'button', form, disabled = false, busy = false, onClick, testId, label, buttonRef, children }: ButtonProps) {
  return (
    <button
      type={type}
      form={form}
      ref={buttonRef ?? null}
      class={`ds-button ${variant}${size === undefined ? '' : ' small'}${iconOnly ? ' icon' : ''}`}
      disabled={disabled}
      aria-busy={busy ? 'true' : undefined}
      aria-disabled={busy ? 'true' : undefined}
      data-testid={testId}
      aria-label={label}
      title={iconOnly ? label : undefined}
      onClick={(e) => {
        if (busy) {
          e.preventDefault();
          return;
        }
        onClick?.();
      }}
    >
      {icon !== undefined && <Icon icon={icon} />}
      {!iconOnly && children}
    </button>
  );
}
