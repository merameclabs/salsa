// The escape chord: the person's own way out of a session's key
// capture (WCAG 2.1.2), with no DOM.
//
// - **The grammar:** two or more of `Ctrl`, `Alt`, `Shift` and `Meta`, in that order, each followed
//   by `+`, then one key named by its `KeyboardEvent.code`: `KeyA`–`KeyZ`, `Digit0`–`Digit9`,
//   `F1`–`F12`, and the named keys below. Tab and Escape are never a chord's key: Tab moves the
//   focus, and Escape leaves full screen. The server's `preferences_put` and the app's `chord.ts`
//   check the same grammar.
// - **The match:** a key event whose `code` is the chord's key, and whose `ctrlKey`, `altKey`,
//   `shiftKey` and `metaKey` are each exactly whether the chord names them.

/** The default chord. */
export const DEFAULT_ESCAPE_CHORD = 'Ctrl+Alt+Shift+Enter';

const MODIFIERS = ['Ctrl', 'Alt', 'Shift', 'Meta'] as const;

const NAMED_KEYS: readonly string[] = [
  'Enter', 'Space', 'Backspace', 'Insert', 'Delete', 'Home', 'End', 'PageUp', 'PageDown',
  'ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight', 'Backquote', 'Minus', 'Equal', 'BracketLeft',
  'BracketRight', 'Backslash', 'Semicolon', 'Quote', 'Comma', 'Period', 'Slash',
];

/** The grammar, as a `RangeError` says it. */
const RULE =
  'two or more of Ctrl, Alt, Shift and Meta, in that order, each followed by +, then one key by its KeyboardEvent.code ' +
  '(KeyA, Digit1, F2, Enter, Slash, …; never Tab or Escape)';

/** A parsed escape chord. */
export interface EscapeChord {
  readonly ctrl: boolean;
  readonly alt: boolean;
  readonly shift: boolean;
  readonly meta: boolean;
  /** The key's `KeyboardEvent.code`. */
  readonly code: string;
}

/** What a key event carries that the match reads. */
export interface EscapeKeyLike {
  readonly code: string;
  readonly ctrlKey: boolean;
  readonly altKey: boolean;
  readonly shiftKey: boolean;
  readonly metaKey: boolean;
}

/** Whether `key` is a code a chord may end with. */
export function isChordKey(key: string): boolean {
  return /^Key[A-Z]$/.test(key) || /^Digit[0-9]$/.test(key) || /^F(?:[1-9]|1[0-2])$/.test(key) || NAMED_KEYS.includes(key);
}

/** Parses `text` by the grammar; a `RangeError` naming the grammar for anything else. */
export function parseEscapeChord(text: string): EscapeChord {
  const bad = (): RangeError => new RangeError(`not an escape chord: ${JSON.stringify(text)} (${RULE})`);
  if (typeof text !== 'string') throw bad();
  const parts = text.split('+');
  const code = parts.pop() ?? '';
  if (parts.length < 2 || !isChordKey(code)) throw bad();
  let last = -1;
  for (const part of parts) {
    const i = (MODIFIERS as readonly string[]).indexOf(part);
    if (i <= last) throw bad();
    last = i;
  }
  return {
    ctrl: parts.includes('Ctrl'),
    alt: parts.includes('Alt'),
    shift: parts.includes('Shift'),
    meta: parts.includes('Meta'),
    code,
  };
}

/** The default, parsed. */
export const DEFAULT_CHORD: EscapeChord = parseEscapeChord(DEFAULT_ESCAPE_CHORD);

/** Whether `e` is `chord`: its key by `code`, and each modifier held exactly when the chord names it. */
export function matchesChord(chord: EscapeChord, e: EscapeKeyLike): boolean {
  return (
    e.code === chord.code &&
    e.ctrlKey === chord.ctrl &&
    e.altKey === chord.alt &&
    e.shiftKey === chord.shift &&
    e.metaKey === chord.meta
  );
}
