// The status pill and the badge.
//
// - A status pill says a state in a word, with the state's colour behind it and a dot before it:
//   `success` (done, active, verified), `warning` (waits for a person), `danger` (failed, refused),
//   `info` (at work, live) or `neutral` (ended, off). The word says the state: the colour only
//   repeats it.
// - A badge is a count beside a name (the navigation's, a tab's). `accent` is for a count of what
//   needs the person; the neutral one for the rest.

import type { ComponentChildren } from 'preact';

export type Tone = 'neutral' | 'success' | 'warning' | 'danger' | 'info';

export function StatusPill({ tone = 'neutral', testId, children }: { readonly tone?: Tone; readonly testId?: string; readonly children: ComponentChildren }) {
  return (
    <span class="ds-pill" data-tone={tone} data-testid={testId}>
      {children}
    </span>
  );
}

export function Badge({ accent = false, testId, children }: { readonly accent?: boolean; readonly testId?: string; readonly children: ComponentChildren }) {
  return (
    <span class={`ds-badge${accent ? ' accent' : ''}`} data-testid={testId}>
      {children}
    </span>
  );
}
