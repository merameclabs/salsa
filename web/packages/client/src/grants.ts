// What a grant source shares (embed-terminal-files): the grants a host's
// backend asks Salsa for, kept one per recording or session while they live, and asked for again
// near their end or when Salsa ended them.

/** A grant this close to its end is asked for again before it is used. */
const EARLY_MS = 15_000;
/** The most grants kept, one per key, the oldest dropped first. */
const KEPT = 8;

/** An error with Salsa's (or the source's) `code`, which the caller keeps. */
export function failure(code: string, message: string): Error {
  return Object.assign(new Error(message), { code });
}

/**
 * The grants `ask` answers, kept by key: the one kept while it lives (unless `fresh`), else a new
 * one, which `valid` must accept or the source fails `grant_source` saying `shape`.
 */
export function keptGrants<G extends { readonly expires_at: string }>(
  ask: (key: string, signal: AbortSignal) => Promise<unknown>,
  valid: (value: unknown) => value is G,
  shape: string,
): (key: string, signal: AbortSignal, fresh: boolean) => Promise<G> {
  const kept = new Map<string, G>();
  return async (key, signal, fresh) => {
    const held = kept.get(key);
    if (!fresh && held !== undefined && Date.parse(held.expires_at) - Date.now() > EARLY_MS) return held;
    const answer = await ask(key, signal);
    if (!valid(answer)) throw failure('grant_source', `the grant source's answer isn't ${shape}`);
    kept.delete(key);
    kept.set(key, answer);
    for (const old of kept.keys()) {
      if (kept.size <= KEPT) break;
      kept.delete(old);
    }
    return answer;
  };
}
