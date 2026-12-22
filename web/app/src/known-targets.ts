// The targets' kinds this page has read in a list (home's targets and its recent ones), so that a
// target's tab opened from there makes its element and starts its session at once, without asking
// `target_get` first: one request fewer before the
// session's connection. The tab still asks `target_get`, beside the session's launch, for what a
// list doesn't say (the file transfers it allows) and to check the kind: a target changed or
// removed since the list was read is shown as it is now (session.tsx), never as the list said.
//
// No DOM, no import: home's chunk carries it without any session code.

/** A target's kind, as a list says it. */
export type ListedKind = 'ssh' | 'vnc' | 'rdp';

const kinds = new Map<string, ListedKind>();

/** Notes the kinds of the targets a list showed: the newest read of a name wins. */
export function noteTargets(items: readonly { readonly name: string; readonly kind: string }[]): void {
  for (const { name, kind } of items) {
    if (kind === 'ssh' || kind === 'vnc' || kind === 'rdp') kinds.set(name, kind);
    else kinds.delete(name);
  }
}

/** The kind a list last said `name` is, or null when none of this page's lists showed it. */
export function knownKind(name: string): ListedKind | null {
  return kinds.get(name) ?? null;
}

/** Forgets every kind (tests). */
export function forgetTargets(): void {
  kinds.clear();
}
