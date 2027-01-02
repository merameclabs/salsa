// A chord for `sendKeys`: zero or more of `Ctrl`, `Alt`, `Shift` and
// `Meta`, each followed by `+`, then one key: a single character (`c`, `C`, `1`, `/`), a named
// key (`Enter`, `Tab`, `Escape`, `Backspace`, `Delete`, `Insert`, `Home`, `End`, `PageUp`,
// `PageDown`, the four arrows, `F1`–`F12`), or a modifier alone (`Meta` presses and releases the
// Windows key). Names are case-sensitive. The sessions turn a chord into a terminal's `Key` or a
// desktop's presses and releases.

import { keysymOf } from './keysym.ts';
import { scancodeOf } from './scancode.ts';
import { KeyAction, Mods } from './swp/index.ts';
import { unshifted } from './unshifted.ts';

export type Modifier = 'Ctrl' | 'Alt' | 'Shift' | 'Meta';

export const MODIFIERS: readonly Modifier[] = ['Ctrl', 'Alt', 'Shift', 'Meta'];

export const NAMED_KEYS: readonly string[] = [
  'Enter', 'Tab', 'Escape', 'Backspace', 'Delete', 'Insert', 'Home', 'End', 'PageUp', 'PageDown',
  'ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight',
  'F1', 'F2', 'F3', 'F4', 'F5', 'F6', 'F7', 'F8', 'F9', 'F10', 'F11', 'F12',
];

export interface Chord {
  /** The modifiers held, in the order the chord names them. */
  readonly modifiers: readonly Modifier[];
  /** The key: one character, a named key, or a modifier pressed alone. */
  readonly key: string;
}

function isModifier(s: string): s is Modifier {
  return (MODIFIERS as readonly string[]).includes(s);
}

/** One printable character: a single code point that isn't a control character. */
function isCharacter(s: string): boolean {
  const points = [...s];
  if (points.length !== 1) return false;
  const c = s.codePointAt(0)!;
  return !(c < 0x20 || (c >= 0x7f && c <= 0x9f));
}

/** Parses `chord`; throws a RangeError, naming it, for anything outside the grammar. */
export function parseChord(chord: string): Chord {
  if (typeof chord !== 'string') throw new RangeError(`a chord is a string, not ${typeof chord}`);
  const modifiers: Modifier[] = [];
  let rest = chord;
  for (;;) {
    const plus = rest.indexOf('+');
    // A modifier followed by `+` and something after it; `Ctrl++` is Ctrl and the key `+`.
    if (plus <= 0 || plus === rest.length - 1) break;
    const name = rest.slice(0, plus);
    if (!isModifier(name)) break;
    if (modifiers.includes(name)) throw new RangeError(`the chord ${JSON.stringify(chord)} names ${name} twice`);
    modifiers.push(name);
    rest = rest.slice(plus + 1);
  }
  if (isCharacter(rest) || NAMED_KEYS.includes(rest)) return { modifiers, key: rest };
  if (isModifier(rest) && !modifiers.includes(rest)) return { modifiers, key: rest };
  throw new RangeError(
    `not a chord: ${JSON.stringify(chord)} (modifiers Ctrl, Alt, Shift and Meta, each followed by +, then one key)`,
  );
}

/** A character's `KeyboardEvent.code` on a US layout, for its scancode (and a terminal's `Key`). */
function characterCode(ch: string): string {
  const lower = ch.toLowerCase();
  if (lower >= 'a' && lower <= 'z' && lower.length === 1) return `Key${lower.toUpperCase()}`;
  if (ch >= '0' && ch <= '9' && ch.length === 1) return `Digit${ch}`;
  const US: Record<string, string> = {
    ' ': 'Space', '-': 'Minus', '=': 'Equal', '[': 'BracketLeft', ']': 'BracketRight', '\\': 'Backslash',
    ';': 'Semicolon', "'": 'Quote', '`': 'Backquote', ',': 'Comma', '.': 'Period', '/': 'Slash',
  };
  return US[ch] ?? '';
}

/** A chord's DOM key name and code, as a terminal's `Key` carries them. */
function domKey(key: string): { key: string; code: string } {
  switch (key) {
    case 'Ctrl':
      return { key: 'Control', code: 'ControlLeft' };
    case 'Alt':
      return { key: 'Alt', code: 'AltLeft' };
    case 'Shift':
      return { key: 'Shift', code: 'ShiftLeft' };
    case 'Meta':
      return { key: 'Meta', code: 'MetaLeft' };
  }
  if (NAMED_KEYS.includes(key)) return { key, code: key };
  return { key, code: characterCode(key) };
}

/** The SWP modifier bits. */
const MOD_BITS: Readonly<Record<Modifier, number>> = { Shift: Mods.shift, Alt: Mods.alt, Ctrl: Mods.ctrl, Meta: Mods.meta };

/** A terminal's one `Key` for `chord`: its key, its code and its modifiers, pressed. */
export function terminalKey(chord: Chord): { key: string; code: string; mods: number; action: number } {
  const mods = chord.modifiers.reduce((m, name) => m | MOD_BITS[name], 0);
  return { ...domKey(chord.key), mods, action: KeyAction.press };
}

/** A desktop's keys for `chord`, pressed in order and released in reverse: each one's keysym and
 * set-1 scancode, as a key with `domKey`'s key and code sends them (a modifier's are the left
 * one's; a character's scancode is its US key's). A letter under Shift is its capital, as a
 * keyboard's is: a VNC server types the keysym it is sent, and lifts Shift for a small one. A
 * character alone that needs Shift (`:`) has it around it, as typed text does. */
export function desktopKeys(chord: Chord): (readonly [number, number])[] {
  const { modifiers, key: alone } = chord;
  const plain = { key: alone, code: '', shiftKey: false, ctrlKey: false, altKey: false, metaKey: false };
  if (modifiers.length === 0 && unshifted(plain)) return desktopKeys({ modifiers: ['Shift'], key: alone });
  const capital = chord.modifiers.includes('Shift') ? chord.key.toUpperCase() : '';
  const last = isCharacter(capital) ? capital : chord.key;
  return [...chord.modifiers, last].map((name) => {
    const { key, code } = domKey(name);
    return [keysymOf(key, code)!, scancodeOf(code) ?? 0] as const;
  });
}
