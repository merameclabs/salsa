// What the command palette finds for what is typed, with no DOM: whether a
// result's text matches, how well, and the word a target's search asks the server for.

/** How well `text` matches `typed`: 0 when it starts with it, 1 when one of its words starts with
 * the first word typed, 2 when it holds each word typed anywhere; null when it doesn't. Case is
 * ignored, and nothing typed matches everything (2). */
export function score(text: string, typed: string): number | null {
  const words = wordsOf(typed);
  if (words.length === 0) return 2;
  const hay = text.toLowerCase();
  if (!words.every((w) => hay.includes(w))) return null;
  if (hay.startsWith(words.join(' '))) return 0;
  const first = words[0] ?? '';
  return hay.split(/[\s\-_.:/,;()]+/).some((w) => w.startsWith(first)) ? 1 : 2;
}

/** The word of `typed` that `target_list`'s `q` searches the names for: its longest, which the
 * names must contain anyway (each word is matched again here); null when nothing is typed, or the
 * word is longer than `q` takes (128 bytes), which no name holds. */
export function targetTerm(typed: string): string | null {
  const longest = wordsOf(typed).reduce((a, b) => (b.length > a.length ? b : a), '');
  if (longest === '' || new TextEncoder().encode(longest).length > 128) return null;
  return longest;
}

/** The session's code typed, when it is one: `s-` and 13 to 24 hex digits,
 * the start of a session's id, which an RDP target logs as the client's name (in capitals, as a
 * Windows log may show it, too); in lowercase, as the id has it. Null for anything else. */
export function sessionCode(typed: string): string | null {
  const code = typed.trim().toLowerCase();
  return /^s-[0-9a-f]{13,24}$/.test(code) ? code : null;
}

/** `items` best first: by score, then by kind (`order`), then as they came. */
export function ranked<T extends { readonly score: number; readonly order: number }>(items: readonly T[]): T[] {
  return items
    .map((item, at) => ({ item, at }))
    .sort((a, b) => a.item.score - b.item.score || a.item.order - b.item.order || a.at - b.at)
    .map(({ item }) => item);
}

function wordsOf(typed: string): string[] {
  return typed.toLowerCase().split(/\s+/).filter((w) => w !== '');
}
