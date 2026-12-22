// The empty state: what a list shows when it has nothing: an icon, a sentence
// that says so, and the action that fills it, when the person may take it.

import type { ComponentChildren } from 'preact';

import { Icon } from './icon.tsx';
import type { Shapes } from './icons.ts';

export interface EmptyStateProps {
  readonly icon: Shapes;
  /** The sentence: what is empty. */
  readonly text: string;
  /** One more line: what would fill it. */
  readonly hint?: string;
  /** The action that fills it. */
  readonly action?: ComponentChildren;
  readonly testId?: string;
}

export function EmptyState({ icon, text, hint, action, testId }: EmptyStateProps) {
  return (
    <div class="ds-empty" data-testid={testId}>
      <Icon icon={icon} />
      <p class="ds-empty-text">{text}</p>
      {hint !== undefined && <p class="ds-empty-hint">{hint}</p>}
      {action}
    </div>
  );
}
