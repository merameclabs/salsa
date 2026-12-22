// The escape chord, as the app reads and writes it, with no DOM: the chord a
// key event makes, whether a text is a chord, and its label for a person.
//
// The grammar is `api/openapi.json`'s pattern for `Preferences.escape_chord`, through `@salsa/api`'s
// `PreferencesSchema`: the server checks the same grammar by hand, and `@salsa/client`'s
// `escapeChord` setter with its own copy. Two or more of Ctrl, Alt, Shift and Meta, in that order,
// then one key by its `KeyboardEvent.code`; never Tab or Escape, so the keyboard is never trapped.

import { PreferencesSchema } from '@salsa/api';

const GRAMMAR = new RegExp(PreferencesSchema.properties.escape_chord.pattern);

/** The default chord: the schema's. */
export const DEFAULT_CHORD: string = PreferencesSchema.properties.escape_chord.default;

/** Whether `text` is a chord by the grammar. */
export function isChord(text: string): boolean {
  return GRAMMAR.test(text);
}

/** What `chordOf` reads of a key event. */
export interface ChordKey {
  readonly code: string;
  readonly ctrlKey: boolean;
  readonly altKey: boolean;
  readonly shiftKey: boolean;
  readonly metaKey: boolean;
}

/** The chord a key event makes, or null when it makes none by the grammar (a lone key, one
 * modifier, a modifier alone, Tab, Escape, …). */
export function chordOf(e: ChordKey): string | null {
  const parts: string[] = [];
  if (e.ctrlKey) parts.push('Ctrl');
  if (e.altKey) parts.push('Alt');
  if (e.shiftKey) parts.push('Shift');
  if (e.metaKey) parts.push('Meta');
  parts.push(e.code);
  const chord = parts.join('+');
  return isChord(chord) ? chord : null;
}

/** The US character of each punctuation key. */
const PUNCTUATION: Readonly<Record<string, string>> = {
  Backquote: '`',
  Minus: '-',
  Equal: '=',
  BracketLeft: '[',
  BracketRight: ']',
  Backslash: '\\',
  Semicolon: ';',
  Quote: "'",
  Comma: ',',
  Period: '.',
  Slash: '/',
};

/** A key's label: `KeyK` is K, `Digit1` 1, a punctuation key its US character, any other its
 * code (`Enter`, `F5`, `ArrowUp`). */
function keyLabel(code: string): string {
  if (/^Key[A-Z]$/.test(code)) return code.slice(3);
  if (/^Digit[0-9]$/.test(code)) return code.slice(5);
  return PUNCTUATION[code] ?? code;
}

/** A chord as a person reads it: `Ctrl+Alt+Shift+K` for `Ctrl+Alt+Shift+KeyK`. */
export function chordLabel(chord: string): string {
  const parts = chord.split('+');
  // `+` isn't a key of the grammar, so the last part is the key.
  const key = parts.pop() ?? '';
  return [...parts, keyLabel(key)].join('+');
}
