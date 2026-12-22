// Whether an agent panel listens (Talk: workspace/agent.tsx): the tab's
// title says so, and one panel listens at a time, so that two never send the same words.

let end: (() => void) | null = null;
const listeners = new Set<(on: boolean) => void>();

/** Whether a panel listens. */
export function listening(): boolean {
  return end !== null;
}

/** Calls `listener` at each change; returns its removal. */
export function onListening(listener: (on: boolean) => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

/** Says that a panel listens, until the returned function is called; another that listened is
 * ended (its `stop`). */
export function startTalk(stop: () => void): () => void {
  end?.();
  end = stop;
  for (const l of listeners) l(true);
  return () => {
    if (end !== stop) return;
    end = null;
    for (const l of listeners) l(false);
  };
}

/** Whether words heard are "stop" or "pause" alone, which pause the run's session: nothing else
 * said is a command to Salsa. */
export function pauses(words: string): boolean {
  return /^(stop|pause)$/i.test(words.replace(/[^\p{L}\s]/gu, '').trim());
}
