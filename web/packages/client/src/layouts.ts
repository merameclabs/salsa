// The keyboard layouts an RDP desktop connects with, and detecting the
// user's from what Chromium's `navigator.keyboard.getLayoutMap()` resolves to.
//
// - Each layout has the id the wire carries (`Open.keyboard`), its name in the page, and its base
//   layer: the character each of 48 keys types with no modifier, in `LAYOUT_CODES`' order. `·`
//   marks a key that isn't compared: a dead key, Japanese's Hankaku/Zenkaku key, and
//   `IntlBackslash` on `us` and `jp`, where platforms differ.
// - `detectLayout` gives the first layout whose every compared key the map types exactly. A key
//   the map lacks is a mismatch, and an empty map, or one that matches no layout, gives `null`: the
//   page then types in translated mode. The Windows layout's base layer is the table's, so a
//   keyboard is physical by default only when it types as the host's layout would.
// - Adding a layout is a row here, in `KEYBOARD_LAYOUTS` (swp/control.ts) and in the Rust tables.

import { KEYBOARD_LAYOUTS, type KeyboardLayoutId } from './swp/control.ts';

/** The 48 `KeyboardEvent.code`s each base layer covers, in its order. */
export const LAYOUT_CODES = [
  'Backquote', 'Digit1', 'Digit2', 'Digit3', 'Digit4', 'Digit5', 'Digit6', 'Digit7', 'Digit8',
  'Digit9', 'Digit0', 'Minus', 'Equal',
  'KeyQ', 'KeyW', 'KeyE', 'KeyR', 'KeyT', 'KeyY', 'KeyU', 'KeyI', 'KeyO', 'KeyP', 'BracketLeft',
  'BracketRight',
  'KeyA', 'KeyS', 'KeyD', 'KeyF', 'KeyG', 'KeyH', 'KeyJ', 'KeyK', 'KeyL', 'Semicolon', 'Quote',
  'Backslash', 'IntlBackslash',
  'KeyZ', 'KeyX', 'KeyC', 'KeyV', 'KeyB', 'KeyN', 'KeyM', 'Comma', 'Period', 'Slash',
] as const;

/** A base layer's key that isn't compared. */
export const SKIP = '·';

export interface KeyboardLayout {
  id: KeyboardLayoutId;
  name: string;
  /** 48 characters, one per `LAYOUT_CODES` entry; `SKIP` for a key that isn't compared. */
  base: string;
}

/** The layouts, in the order detection tries them. */
export const LAYOUTS: readonly KeyboardLayout[] = [
  { id: 'us', name: 'English (US)', base: "`1234567890-=qwertyuiop[]asdfghjkl;'\\·zxcvbnm,./" },
  { id: 'gb', name: 'English (UK)', base: "`1234567890-=qwertyuiop[]asdfghjkl;'#\\zxcvbnm,./" },
  { id: 'de', name: 'German', base: '·1234567890ß·qwertzuiopü+asdfghjklöä#<yxcvbnm,.-' },
  { id: 'fr', name: 'French', base: '²&é"\'(-è_çà)=azertyuiop·$qsdfghjklmù*<wxcvbn,;:!' },
  { id: 'es', name: 'Spanish', base: "º1234567890'¡qwertyuiop·+asdfghjklñ·ç<zxcvbnm,.-" },
  { id: 'it', name: 'Italian', base: "\\1234567890'ìqwertyuiopè+asdfghjklòàù<zxcvbnm,.-" },
  { id: 'se', name: 'Swedish', base: "§1234567890+·qwertyuiopå·asdfghjklöä'<zxcvbnm,.-" },
  { id: 'jp', name: 'Japanese (JIS)', base: '·1234567890-^qwertyuiop@[asdfghjkl;:]·zxcvbnm,./' },
];

// The ids are the wire's, in its order.
if (LAYOUTS.map((l) => l.id).join() !== KEYBOARD_LAYOUTS.join()) {
  throw new Error('layouts.ts and KEYBOARD_LAYOUTS disagree');
}

/** What `getLayoutMap()` resolves to, as `detectLayout` reads it. */
export interface LayoutMapLike {
  readonly size: number;
  get(code: string): string | undefined;
}

/** The first layout, in `LAYOUTS`' order, whose every compared key `map` types; else `null`. */
export function detectLayout(map: LayoutMapLike): KeyboardLayoutId | null {
  if (map.size === 0) return null;
  for (const layout of LAYOUTS) {
    const chars = [...layout.base];
    if (LAYOUT_CODES.every((code, i) => chars[i] === SKIP || map.get(code) === chars[i])) return layout.id;
  }
  return null;
}

/** A layout's name in the page. */
export function layoutName(id: KeyboardLayoutId): string {
  return LAYOUTS.find((l) => l.id === id)?.name ?? id;
}

/** Whether `value` is a layout id. */
export function isLayoutId(value: string): value is KeyboardLayoutId {
  return (KEYBOARD_LAYOUTS as readonly string[]).includes(value);
}

/** The browser's layout, asked once: `navigator.keyboard.getLayoutMap()` where it
 * exists (Chromium), detected; `null` where it doesn't, or rejects. */
export async function browserLayout(): Promise<KeyboardLayoutId | null> {
  const keyboard = (navigator as { keyboard?: { getLayoutMap?: () => Promise<LayoutMapLike> } }).keyboard;
  if (typeof keyboard?.getLayoutMap !== 'function') return null;
  try {
    return detectLayout(await keyboard.getLayoutMap());
  } catch {
    return null;
  }
}
