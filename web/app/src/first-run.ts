// First run's link, with no DOM: the code a first-run link carries in
// its fragment (`#code=K7QM-3XPA-…`), and a code as a person typed it, in the form the server
// compares (no `-` or spaces, uppercase).

/** The code in a URL's fragment (`location.hash`, with or without its `#`), as the line writes it,
 * or null if it has none. */
export function codeFromFragment(hash: string): string | null {
  const text = hash.startsWith('#') ? hash.slice(1) : hash;
  const code = new URLSearchParams(text).get('code');
  return code === null || normalizeCode(code) === '' ? null : formatCode(code);
}

/** A typed code as the server compares it: without `-` and white space, uppercased. */
export function normalizeCode(text: string): string {
  return text.replace(/[-\s]/g, '').toUpperCase();
}

/** A code as the server's line writes it: groups of four, joined by `-`. */
export function formatCode(text: string): string {
  return (normalizeCode(text).match(/.{1,4}/g) ?? []).join('-');
}
