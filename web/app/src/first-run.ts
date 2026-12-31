// First run's link: the code a first-run link (and an invitation's) carries in
// its fragment (`#code=K7QM-3XPA-…`), and a code as a person typed it, in the form the server
// compares (no `-` or spaces, uppercase). No DOM but in `takeCode`, which takes the code out of the
// page's address.

/** The code in a URL's fragment (`location.hash`, with or without its `#`), as the line writes it,
 * or null if it has none. */
export function codeFromFragment(hash: string): string | null {
  const text = hash.startsWith('#') ? hash.slice(1) : hash;
  const code = new URLSearchParams(text).get('code');
  return code === null || normalizeCode(code) === '' ? null : formatCode(code);
}

/** The fragment's code, else the one this history entry kept under `kept`; taken out of the URL,
 * and kept in the entry's state, so that a reload of the tab still has it (and the URL, its title
 * and the address bar don't). */
export function takeCode(kept: string): string | null {
  const had: unknown = (history.state as Record<string, unknown> | null)?.[kept];
  const code = codeFromFragment(location.hash) ?? (typeof had === 'string' ? had : null);
  if (location.hash !== '' || code !== null) {
    const state = code === null ? history.state : { ...((history.state as object | null) ?? {}), [kept]: code };
    history.replaceState(state, '', location.pathname + location.search);
  }
  return code;
}

/** A typed code as the server compares it: without `-` and white space, uppercased. */
export function normalizeCode(text: string): string {
  return text.replace(/[-\s]/g, '').toUpperCase();
}

/** A code as the server's line writes it: groups of four, joined by `-`. */
export function formatCode(text: string): string {
  return (normalizeCode(text).match(/.{1,4}/g) ?? []).join('-');
}
