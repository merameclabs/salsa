// Whether the server has a model provider, as Administration > Agents last read it: the page header's
// Add an agent (the shell's) is the page's main action only once one exists. Until then Set up a
// provider is, in the page's call-out: an agent with its own key isn't how a person gets an agent.
// A module of the entry's, so that the shell and the view share it.

import { useEffect, useState } from 'preact/hooks';

/** null until read, or when it can't be. */
let known: boolean | null = null;
const listeners = new Set<() => void>();

/** The view says what it read. */
export function providerKnown(exists: boolean | null): void {
  known = exists;
  for (const listener of listeners) listener();
}

/** Whether a provider exists, as last read: again whenever the view reads. */
export function useProviderKnown(): boolean | null {
  const [now, setNow] = useState(known);
  useEffect(() => {
    const listener = () => setNow(known);
    listeners.add(listener);
    listener();
    return () => void listeners.delete(listener);
  }, []);
  return now;
}
