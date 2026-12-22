// X keysyms from `KeyboardEvent.key`, for a desktop session's `KeySym`.
//
// A key of one code point C is C for 0x20–0x7E and 0xA0–0xFF (Latin-1), and 0x01000000 + C
// otherwise (X's Unicode keysyms). Named keys and modifiers have their X keysyms; a modifier on
// the right (its `code` ends with `Right`) has the right one's. Dead keys, `Unidentified`,
// `Process` and composition send nothing as keys: their text comes through the desktop's text
// field (compose.ts), as keysyms by code point (`textKeysyms`).
//
// A release sends the keysym its press sent, looked up by `code`: Shift released first turns `A`
// into `a`. The tracker releases what it holds, newest first, when the page loses focus.

/** The keysyms of named keys. */
export const NAMED_KEYSYMS: Readonly<Record<string, number>> = {
  Backspace: 0xff08,
  Tab: 0xff09,
  Enter: 0xff0d,
  Escape: 0xff1b,
  Delete: 0xffff,
  Home: 0xff50,
  ArrowLeft: 0xff51,
  ArrowUp: 0xff52,
  ArrowRight: 0xff53,
  ArrowDown: 0xff54,
  PageUp: 0xff55,
  PageDown: 0xff56,
  End: 0xff57,
  Insert: 0xff63,
  ContextMenu: 0xff67,
  Pause: 0xff13,
  ScrollLock: 0xff14,
  PrintScreen: 0xff61,
  NumLock: 0xff7f,
  CapsLock: 0xffe5,
  AltGraph: 0xfe03,
  ...Object.fromEntries(Array.from({ length: 12 }, (_, i) => [`F${i + 1}`, 0xffbe + i])),
};

/** Modifiers: the left keysym, then the right. */
const MODIFIERS: Readonly<Record<string, readonly [number, number]>> = {
  Shift: [0xffe1, 0xffe2],
  Control: [0xffe3, 0xffe4],
  Alt: [0xffe9, 0xffea],
  Meta: [0xffeb, 0xffec],
};

/** A code point's keysym: itself in Latin-1's printable ranges, and 0x01000000 + it otherwise. */
function pointKeysym(c: number): number {
  return (c >= 0x20 && c <= 0x7e) || (c >= 0xa0 && c <= 0xff) ? c : 0x0100_0000 + c;
}

/** The keysym a key sends, or `null` for one that sends nothing. */
export function keysymOf(key: string, code: string): number | null {
  const modifier = MODIFIERS[key];
  if (modifier !== undefined) return code.endsWith('Right') ? modifier[1] : modifier[0];
  const named = NAMED_KEYSYMS[key];
  if (named !== undefined) return named;
  const points = [...key];
  if (points.length !== 1) return null;
  const c = points[0]!.codePointAt(0)!;
  // A C0 control (a key event whose `key` is "\0", as xdotool's typing of a character with no
  // key in the layout gives) types nothing: no keysym, as `textKeysyms` skips it.
  if (c < 0x20) return null;
  return pointKeysym(c);
}

/** Return's and Tab's keysyms. */
const RETURN = NAMED_KEYSYMS.Enter!;
const TAB = NAMED_KEYSYMS.Tab!;

/**
 * The keysyms that type `text`, one for each code point, each to be pressed
 * and released: a line feed is Return, a tab is Tab, other C0 controls and DEL are skipped, and
 * the rest follow `keysymOf`'s rule. The text is split by code point, never by UTF-16 unit, and a
 * lone surrogate, which is no character, is skipped.
 */
export function textKeysyms(text: string): number[] {
  const keysyms: number[] = [];
  for (const point of text) {
    const c = point.codePointAt(0)!;
    if (c === 0x0a) keysyms.push(RETURN);
    else if (c === 0x09) keysyms.push(TAB);
    else if (c < 0x20 || c === 0x7f || (c >= 0xd800 && c <= 0xdfff)) continue;
    else keysyms.push(pointKeysym(c));
  }
  return keysyms;
}

/** What a key event carries that the tracker reads. */
export interface KeyEventLike {
  key: string;
  code: string;
  isComposing: boolean;
}

/** The keys a desktop view holds, by `code`, in the order they were pressed. */
export class KeyTracker {
  readonly #held = new Map<string, number>();

  /** A keydown, repeats included: the keysym to press, or `null` to send nothing. */
  down(e: KeyEventLike): number | null {
    if (e.isComposing) return null;
    const keysym = keysymOf(e.key, e.code);
    if (keysym === null) return null;
    // A repeat keeps the key's place; a new press goes last.
    if (!this.#held.has(e.code)) this.#held.set(e.code, keysym);
    return keysym;
  }

  /** A keyup: the keysym its press sent, or `null` if this view didn't press it. */
  up(e: { code: string }): number | null {
    const keysym = this.#held.get(e.code);
    if (keysym === undefined) return null;
    this.#held.delete(e.code);
    return keysym;
  }

  /** Every held keysym, newest first; the tracker then holds none. */
  releaseAll(): number[] {
    return this.releaseAllKeys().map(([keysym]) => keysym);
  }

  /** Every held keysym with its key's `code`, newest first; the tracker then holds none. */
  releaseAllKeys(): Array<[keysym: number, code: string]> {
    const keys = [...this.#held.entries()].map(([code, keysym]): [number, string] => [keysym, code]).reverse();
    this.#held.clear();
    return keys;
  }

  get size(): number {
    return this.#held.size;
  }
}
