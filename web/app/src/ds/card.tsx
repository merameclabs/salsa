// The card: a raised surface that groups what belongs together (an item of a
// list, a panel, a form's section). `needs` marks one that waits for the person, by its edge; the
// words in it say so too.

import type { ComponentChildren } from 'preact';

export function Card({ needs = false, testId, children }: { readonly needs?: boolean; readonly testId?: string; readonly children: ComponentChildren }) {
  return (
    <div class={`ds-card${needs ? ' needs' : ''}`} data-testid={testId}>
      {children}
    </div>
  );
}
