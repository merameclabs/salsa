// Where a value in a narrow column may break. A table's cell breaks
// between words, as text does, and never inside a short one ("admin", "Withdraw"). A word longer
// than `WHOLE` (an email, a host) may also break after its punctuation ("frank@" / "example.test"),
// and a part of it still longer than `WHOLE` (a 63-character name, a 200-character host) anywhere:
// so no value the server takes widens its table past the page, and the room goes to the short words
// first. The breaks are only chances: a column with room keeps the word whole.

/** The longest word, or part of one, that never breaks. */
export const WHOLE = 16;

const AFTER = /(?<=[@._\-:/+,;=&?#])/;

/** A piece of a value: `long` breaks anywhere; the others only at their spaces. */
export interface Piece {
  readonly text: string;
  readonly long: boolean;
}

/** `text` in pieces: a narrow column may break between two of them (a `<wbr>`), inside a long one
 * anywhere, and inside the others only at their spaces. They join to `text`. */
export function pieces(text: string): Piece[] {
  const out: Piece[] = [];
  let open = '';
  const close = () => {
    if (open !== '') out.push({ text: open, long: false });
    open = '';
  };
  for (const token of text.split(/(\s+)/)) {
    if (token.length <= WHOLE || /\s/.test(token)) {
      open += token;
      continue;
    }
    token.split(AFTER).forEach((part, k) => {
      if (k > 0 || part.length > WHOLE) close();
      if (part.length > WHOLE) out.push({ text: part, long: true });
      else open += part;
    });
  }
  close();
  return out.length === 0 ? [{ text, long: false }] : out;
}
