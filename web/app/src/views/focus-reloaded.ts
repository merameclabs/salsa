// The focus after a form's Reload (its "changed since you opened it" alert): Reload puts the page
// in Loading, which takes the form and the button away, so the focus falls to the page's body. Where
// the reload ends, the focus goes, so that a person on the keyboard or a screen reader is never left
// at the top of the document:
// - the form back, as it is now: its first control (`target`), named;
// - what the form edits gone meanwhile (not found): the page's heading, the not-found words after it;
// - the reload failed: the error's Retry, which loads again and is followed the same way.
// Only when the focus is still nowhere: a person who moved it meanwhile keeps it where they put it.

import { useEffect, useRef } from 'preact/hooks';

import { retryButton } from './states.tsx';

/** Where a page's load stands: its `loaded.state`. */
export type LoadState = 'loading' | 'ready' | 'not-found' | 'error';

/**
 * Returns what Reload calls, before it loads again. `loaded` is the page's load state (a new value
 * at each load), `state` its kind, and `target` the form's first control once it is shown.
 */
export function useFocusReloaded(loaded: unknown, state: LoadState, target: () => HTMLElement | null): () => void {
  const armed = useRef(false);
  useEffect(() => {
    if (!armed.current || state === 'loading') return;
    // An error's Retry is a reload too: it stays armed until the load ends one way or the other.
    if (state !== 'error') armed.current = false;
    const active = document.activeElement;
    if (active !== null && active !== document.body) return;
    const to = state === 'ready' ? target() : state === 'error' ? retryButton() : document.querySelector<HTMLElement>('main h1');
    to?.focus();
  }, [loaded]);
  return () => {
    armed.current = true;
  };
}
