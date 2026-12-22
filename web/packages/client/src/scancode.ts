// PC/AT set-1 scancodes from `KeyboardEvent.code`, for an RDP desktop's
// `Scancode`: RDP's physical keyboard. The server's layout turns them into characters, so the
// browser's own layout doesn't matter; the server's is fixed at connect.
//
// The table is Windows' numbering, as the "win" column of Chromium's `dom_code_data.inc` gives it:
// a make code 0x01–0x7F, or 0xE0xx for a key with the 0xE0 prefix. A code not in it sends
// nothing, and its default isn't prevented: Pause (whose make code has the 0xE1 prefix),
// `Unidentified`, and the media and browser keys.
//
// A keydown sends a press, repeats included: RDP repeats a key by its repeated make codes. A keyup
// sends a release for a code that is held. The tracker releases what it holds, newest first, when
// the page loses focus.
//
// The tracker also keeps what each held key means as a keysym (keysym.ts's `keysymOf` of its
// press's `key`): a demonstration's tap is told keys by keysym, in
// physical mode too, and a release means what its press did (Shift released first, `A` stays `A`).

import { keysymOf } from './keysym.ts';

const letters = 'QWERTYUIOP';
const home = 'ASDFGHJKL';
const bottom = 'ZXCVBNM';

/** `KeyboardEvent.code` to its set-1 scancode. */
export const SCANCODES: Readonly<Record<string, number>> = {
  Escape: 0x01,
  ...Object.fromEntries(Array.from({ length: 9 }, (_, i) => [`Digit${i + 1}`, 0x02 + i])),
  Digit0: 0x0b,
  Minus: 0x0c,
  Equal: 0x0d,
  Backspace: 0x0e,
  Tab: 0x0f,
  ...Object.fromEntries([...letters].map((c, i) => [`Key${c}`, 0x10 + i])),
  BracketLeft: 0x1a,
  BracketRight: 0x1b,
  Enter: 0x1c,
  ControlLeft: 0x1d,
  ...Object.fromEntries([...home].map((c, i) => [`Key${c}`, 0x1e + i])),
  Semicolon: 0x27,
  Quote: 0x28,
  Backquote: 0x29,
  ShiftLeft: 0x2a,
  Backslash: 0x2b,
  ...Object.fromEntries([...bottom].map((c, i) => [`Key${c}`, 0x2c + i])),
  Comma: 0x33,
  Period: 0x34,
  Slash: 0x35,
  ShiftRight: 0x36,
  NumpadMultiply: 0x37,
  AltLeft: 0x38,
  Space: 0x39,
  CapsLock: 0x3a,
  ...Object.fromEntries(Array.from({ length: 10 }, (_, i) => [`F${i + 1}`, 0x3b + i])),
  NumLock: 0x45,
  ScrollLock: 0x46,
  Numpad7: 0x47,
  Numpad8: 0x48,
  Numpad9: 0x49,
  NumpadSubtract: 0x4a,
  Numpad4: 0x4b,
  Numpad5: 0x4c,
  Numpad6: 0x4d,
  NumpadAdd: 0x4e,
  Numpad1: 0x4f,
  Numpad2: 0x50,
  Numpad3: 0x51,
  Numpad0: 0x52,
  NumpadDecimal: 0x53,
  IntlBackslash: 0x56,
  F11: 0x57,
  F12: 0x58,
  NumpadEqual: 0x59,
  F13: 0x64,
  F14: 0x65,
  F15: 0x66,
  F16: 0x67,
  F17: 0x68,
  F18: 0x69,
  F19: 0x6a,
  F20: 0x6b,
  F21: 0x6c,
  F22: 0x6d,
  F23: 0x6e,
  KanaMode: 0x70,
  Lang2: 0x71,
  Lang1: 0x72,
  IntlRo: 0x73,
  F24: 0x76,
  Convert: 0x79,
  NonConvert: 0x7b,
  IntlYen: 0x7d,
  NumpadComma: 0x7e,
  // The 0xE0-prefixed keys.
  NumpadEnter: 0xe01c,
  ControlRight: 0xe01d,
  NumpadDivide: 0xe035,
  PrintScreen: 0xe037,
  AltRight: 0xe038,
  Home: 0xe047,
  ArrowUp: 0xe048,
  PageUp: 0xe049,
  ArrowLeft: 0xe04b,
  ArrowRight: 0xe04d,
  End: 0xe04f,
  ArrowDown: 0xe050,
  PageDown: 0xe051,
  Insert: 0xe052,
  Delete: 0xe053,
  MetaLeft: 0xe05b,
  MetaRight: 0xe05c,
  ContextMenu: 0xe05d,
};

/** The scancode a key's `code` sends, or `null` for one that sends nothing. */
export function scancodeOf(code: string): number | null {
  return Object.hasOwn(SCANCODES, code) ? SCANCODES[code]! : null;
}

/** The keys an RDP desktop view holds, by scancode, in the order they were pressed. */
export class ScancodeTracker {
  readonly #held: number[] = [];
  /** The keysym each scancode's last press meant, or null for one that means none. */
  readonly #meant = new Map<number, number | null>();

  /** A keydown, repeats included: the scancode to press, or `null` to send nothing. */
  down(e: { code: string; key?: string; isComposing?: boolean }): number | null {
    if (e.isComposing === true) return null;
    const code = scancodeOf(e.code);
    if (code === null) return null;
    // A repeat keeps the key's place; a new press goes last.
    if (!this.#held.includes(code)) {
      this.#held.push(code);
      this.#meant.set(code, e.key === undefined ? null : keysymOf(e.key, e.code));
    }
    return code;
  }

  /** The keysym scancode `code`'s press meant (as it is pressed, and as it is released), or
   * `null` for a key that means none. */
  meant(code: number): number | null {
    return this.#meant.get(code) ?? null;
  }

  /** A keyup: the scancode to release, or `null` if this view didn't press it. */
  up(e: { code: string }): number | null {
    const code = scancodeOf(e.code);
    const at = code === null ? -1 : this.#held.indexOf(code);
    if (at < 0) return null;
    this.#held.splice(at, 1);
    return code;
  }

  /** Every held scancode, newest first; the tracker then holds none. */
  releaseAll(): number[] {
    return this.#held.splice(0).reverse();
  }

  get size(): number {
    return this.#held.length;
  }
}
