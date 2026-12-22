// How an RDP desktop is typed: the mode and the layout each `Open`
// sends, the user's setting for them, and the lock states sent when the desktop takes the
// keyboard.
//
// - **The mode** is decided at each `Open` of an rdp target and kept for the session: the query
//   (`?keyboard=physical|translated`) first, then the setting, then the detected layout.
//   *Physical* sends scancodes and names its layout in `Open.keyboard` when it knows one;
//   *translated* sends keysyms and names none, so the host connects with US. A vnc target, and a
//   session the page joins, are always translated, with no layout.
// - **The setting** is `localStorage`'s `salsa.keyboard.layout` (`auto`, `translated` or a layout
//   id; absent or unknown is `auto`) and `salsa.keyboard.cmd-ctrl` (`on` or `off`; absent is on
//   for an Apple platform). A storage that throws leaves the defaults.
// - **The lock states** (`LockSync`): when the desktop's text field gains focus a `Sync` is due.
//   It goes before the first key or pointer event after that which isn't a lock key's own, with
//   that event's `getModifierState()`. A lock key's own event can't be trusted for the state
//   (platforms report it before or after the toggle), so its events go as usual first: the
//   server's stale state toggles, and the `Sync` then sets it right. A vnc desktop's (the VNC
//   keyboard extensions) also goes whenever an event reports states other than the last sent:
//   its adapter toggles the server's lock keys to match, where Mac's Caps Lock sends no press.

import { isLayoutId } from './layouts.ts';
import type { KeyboardLayoutId } from './swp/control.ts';
import { Locks } from './swp/input.ts';

/** `localStorage`'s keys. */
export const LAYOUT_KEY = 'salsa.keyboard.layout';
export const CMD_CTRL_KEY = 'salsa.keyboard.cmd-ctrl';

/** The setting: detection, translated mode, or a layout the user chose. */
export type LayoutSetting = 'auto' | 'translated' | KeyboardLayoutId;

/** What an `Open` of an rdp target does with the keyboard. */
export interface KeyboardChoice {
  mode: 'physical' | 'translated';
  /** `Open.keyboard`: the layout the host connects with, or `null` for none (US). */
  layout: KeyboardLayoutId | null;
}

/** The keyboard's mode, from the query's `keyboard` (or `null`), the setting, and the detected layout. */
export function keyboardMode(
  query: string | null,
  setting: LayoutSetting,
  detected: KeyboardLayoutId | null,
): KeyboardChoice {
  if (query === 'physical') {
    const layout = isLayoutId(setting) ? setting : detected;
    return { mode: 'physical', layout };
  }
  if (query === 'translated' || setting === 'translated') return { mode: 'translated', layout: null };
  if (setting !== 'auto') return { mode: 'physical', layout: setting };
  return detected === null ? { mode: 'translated', layout: null } : { mode: 'physical', layout: detected };
}

/** Whether `value` is a setting's value. */
export function isLayoutSetting(value: string): value is LayoutSetting {
  return value === 'auto' || value === 'translated' || isLayoutId(value);
}

/** The storage the settings live in: `localStorage`, or a stand-in. */
export interface SettingsStorage {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
}

/** The stored settings, or their defaults: `auto`, and the remap on for an Apple platform. */
export function loadSettings(storage: SettingsStorage, apple: boolean): { layout: LayoutSetting; cmdCtrl: boolean } {
  let layout: LayoutSetting = 'auto';
  let cmdCtrl = apple;
  try {
    const stored = storage.getItem(LAYOUT_KEY);
    if (stored !== null && isLayoutSetting(stored)) layout = stored;
    const remap = storage.getItem(CMD_CTRL_KEY);
    if (remap === 'on') cmdCtrl = true;
    else if (remap === 'off') cmdCtrl = false;
  } catch {
    // Storage refused: the defaults.
  }
  return { layout, cmdCtrl };
}

/** Stores a setting; a storage that throws keeps it for this page only. */
export function saveSetting(storage: SettingsStorage, key: string, value: string): void {
  try {
    storage.setItem(key, value);
  } catch {
    // Storage refused.
  }
}

/** The lock keys, whose own events don't send the lock states. */
const LOCK_CODES = new Set(['CapsLock', 'NumLock', 'ScrollLock']);

/** What a key or pointer event carries that `LockSync` reads. */
export interface ModifierStateLike {
  /** A key event's `code`; a pointer event has none. */
  code?: string;
  /** The event's type: a lock key's `keyup` ends its press. */
  type?: string;
  getModifierState(key: string): boolean;
}

/** The lock states an event reports, as `Sync.locks`: Scroll Lock 1, Num Lock 2, Caps Lock 4. The
 * browser has no Kana lock, so bit 3 is never set. */
export function lockStates(e: ModifierStateLike): number {
  let locks = 0;
  if (e.getModifierState('ScrollLock')) locks |= Locks.scrollLock;
  if (e.getModifierState('NumLock')) locks |= Locks.numLock;
  if (e.getModifierState('CapsLock')) locks |= Locks.capsLock;
  return locks;
}

/** At most one `Sync` per focus, before the first event after it that isn't a lock
 * key's own, and only while `enabled` (a session the page opened and controls). Never while a
 * lock key is down: the `Sync` waits for its release, so it can't land between the press that
 * toggles the server's state and the release. With `changes` (a vnc session's), one more
 * whenever an event after that reports other states than the last sent. */
export class LockSync {
  readonly #send: (locks: number) => void;
  readonly #enabled: () => boolean;
  readonly #changes: () => boolean;
  #due = false;
  /** The states last sent since the focus, or null. */
  #last: number | null = null;
  /** The lock keys pressed since the focus and not released. */
  readonly #locksDown = new Set<string>();

  constructor(send: (locks: number) => void, enabled: () => boolean, changes: () => boolean = () => false) {
    this.#send = send;
    this.#enabled = enabled;
    this.#changes = changes;
  }

  /** The desktop took the keyboard: a `Sync` is due. A lock key held before it isn't known to be
   * held now. */
  focus(): void {
    this.#due = true;
    this.#last = null;
    this.#locksDown.clear();
  }

  /** Nothing is due: a new session starts. */
  reset(): void {
    this.#due = false;
    this.#last = null;
    this.#locksDown.clear();
  }

  /** A key or pointer event is about to be sent: the lock states go first, if due. */
  before(e: ModifierStateLike): void {
    if (e.code !== undefined && LOCK_CODES.has(e.code)) {
      if (e.type === 'keyup') this.#locksDown.delete(e.code);
      else this.#locksDown.add(e.code);
      return;
    }
    if (this.#locksDown.size > 0 || !this.#enabled()) return;
    const locks = lockStates(e);
    const changed = this.#last !== null && locks !== this.#last && this.#changes();
    if (!this.#due && !changed) return;
    this.#due = false;
    this.#last = locks;
    this.#send(locks);
  }
}
