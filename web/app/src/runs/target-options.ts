// What the target picker (runs/target-picker.tsx) offers, with no DOM: the word it asks the server
// for, and its options, the person's recent targets first.

/** A target as the picker shows it. */
export interface Pickable {
  readonly name: string;
  readonly kind: 'ssh' | 'vnc' | 'rdp';
  readonly host?: string | null;
  /** The folder it is in, its path; none (absent or null) for none. */
  readonly group?: string | null;
}

export interface PickOption {
  readonly target: Pickable;
  /** One of the targets the person opened last. */
  readonly recent: boolean;
}

/** The most options the server is asked for as the person types. */
export const FOUND_LIMIT = 20;

/** What `target_list`'s `q` is asked for `text`: lowercased and trimmed; '' when nothing is typed;
 * null when no name can hold it (a name is 1–63 of a–z, 0–9 and `-`), which asks nothing. */
export function searchTerm(text: string): string | null {
  const term = text.trim().toLowerCase();
  if (term === '') return '';
  return /^[a-z0-9-]{1,63}$/.test(term) ? term : null;
}

/** The options for `term` (searchTerm's): with `only` (a skill's targets), those of them whose name
 * holds it; else, with nothing typed, `first` (the first page of the person's targets); else
 * `found` (the server's answer for it). The recent ones that match come first, in their order, and
 * each name once; `exclude`d names never. */
export function pickOptions({
  term,
  recent,
  first,
  found,
  only,
  exclude = [],
}: {
  readonly term: string | null;
  readonly recent: readonly Pickable[];
  readonly first: readonly Pickable[];
  readonly found: readonly Pickable[];
  readonly only: readonly Pickable[] | null;
  readonly exclude?: readonly string[];
}): PickOption[] {
  if (term === null) return [];
  const matches = (x: Pickable) => x.name.includes(term);
  const allowed = only === null ? null : new Set(only.map((x) => x.name));
  const rest = only !== null ? only.filter(matches) : term === '' ? first : found.filter(matches);
  const seen = new Set(exclude);
  const options: PickOption[] = [];
  for (const target of recent) {
    if (seen.has(target.name) || !matches(target) || (allowed !== null && !allowed.has(target.name))) continue;
    seen.add(target.name);
    options.push({ target, recent: true });
  }
  for (const target of rest) {
    if (seen.has(target.name)) continue;
    seen.add(target.name);
    options.push({ target, recent: false });
  }
  return options;
}

/** What a name typed in full and left in the field (or Entered) is, before it is chosen: `known`
 * (as listed: one of the targets the picker read has it), `refused` (no name can hold it, or a
 * skill's targets, `only`, don't), or `ask` (the server is asked whether the person may use it). */
export type Typed = { readonly kind: 'known' | 'ask'; readonly name: string } | { readonly kind: 'refused' };

export function typedName(text: string, read: readonly (readonly Pickable[])[], only: readonly Pickable[] | null): Typed {
  const term = searchTerm(text);
  if (term === null || term === '') return { kind: 'refused' };
  const listed = (only ?? read.flat()).find((x) => x.name === term);
  if (listed !== undefined) return { kind: 'known', name: listed.name };
  return only === null ? { kind: 'ask', name: term } : { kind: 'refused' };
}
