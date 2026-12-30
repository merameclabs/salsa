// An agent's words as the person who decides on them reads them: what would show as nothing is
// written out, so that nothing in them hides (a control character, one that turns the text's
// direction, one of no width: `[U+202e]`; a line's last spaces, many spaces and many line breaks: by
// their number). The server says a held act so in a chat too (crates/salsa-edge/src/visible.rs):
// both tests have the same cases. The app's build has it in the chunk every page loads.

/** `text` with what a screen draws as nothing written out: for whoever shows a held act to the
 * person who decides on it. */
export const shown = (text: string): string =>
  text
    .replace(/\r\n/g, '\n')
    .replace(/ {20,}|[ \t]+(?=\n|$)/g, (s) => `[${s.length} blank]`)
    .replace(/\n{4,}/g, (s) => `\n[${s.length} line breaks]\n`)
    .replace(/(?![\n\t ])[\p{Cc}\p{Cf}\p{Z}\u115f\u1160\u2800\u3164\uffa0]/gu, (c) => `[U+${c.codePointAt(0)!.toString(16)}]`);
