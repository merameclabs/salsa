// The desktop's key events before the composer: AltGr on a Windows
// browser, Cmd as Ctrl, and the releases macOS never fires. Both modes, every desktop.
//
// - **AltGr on Windows.** A Windows browser reports AltGr as a `keydown` of `ControlLeft` and then
//   one of `AltRight`, with the same `timeStamp`. So a `ControlLeft` keydown, while no ControlLeft
//   is held, is kept back (its default prevented) for up to `ALTGR_HOLD_MS`. If the next keydown
//   is `AltRight` within `ALTGR_PAIR_MS` of it, it is AltGr: the Control is never sent, nor its
//   repeats and its keyup, and the `AltRight` goes as `key` `AltGraph` (ISO_Level3_Shift, or
//   Right Alt's scancode). Otherwise the Control goes first, then whatever came: another keydown,
//   any keyup, a pointer button or wheel (`beforePointer`), or nothing once `ALTGR_HOLD_MS` has
//   passed, so that a quick Ctrl+click is still one. Off Windows nothing is kept back.
// - **Cmd as Ctrl.** While the remap is on, a `MetaLeft` or `MetaRight` event goes as
//   `ControlLeft` or `ControlRight` (`key` `Control`). Only the Meta key's own events change: the
//   composer still reads the chords from each event's flags, so Cmd+V on a Mac still pastes the
//   local clipboard. A Meta's keyup goes as its keydown went, whatever the remap says by then.
// - **Mac's releases.** macOS fires no keyup for a key pressed while Cmd is held. So on an Apple
//   platform a Meta's keyup first releases, newest first, every key pressed after that Meta's
//   keydown and still held, then the Meta itself. The other Meta key, if held, stays: macOS fires
//   its keyup, and keys pressed after it are released with it. A Meta whose keydown the filter
//   never saw (Cmd held as the desktop took focus) releases every held key pressed with Cmd down.

import type { KeyLike } from './compose.ts';
import type { Timers } from './pointer.ts';

/** How long a Windows `ControlLeft` keydown is kept back, waiting for AltGr's `AltRight`. */
export const ALTGR_HOLD_MS = 100;
/** The most an `AltRight` keydown may follow its `ControlLeft`'s to make AltGr. */
export const ALTGR_PAIR_MS = 50;

/** A key event as the filter reads it: the composer's fields and the event's `timeStamp`. */
export interface FilterKey extends KeyLike {
  timeStamp: number;
}

/** Where the filter's events go: the composer's keydown and keyup, each true if the event's
 * default should be prevented. */
export interface FilterOutputs {
  keydown(e: KeyLike): boolean;
  keyup(e: KeyLike): boolean;
}

/** The platform, and the remap's switch. */
export interface FilterOptions {
  windows: boolean;
  apple: boolean;
  /** Whether Cmd goes as Ctrl now: read at each Meta keydown. */
  cmdCtrl(): boolean;
}

/** Whether `navigator.platform` names Windows. */
export function windowsPlatform(platform: string): boolean {
  return platform.startsWith('Win');
}

/** A key event's fields, kept past the event, with some changed. */
function copy(e: KeyLike, change: Partial<KeyLike> = {}): KeyLike {
  const { key, code, isComposing, keyCode, ctrlKey, altKey, shiftKey, metaKey } = e;
  const out: KeyLike = { key, code, isComposing, ctrlKey, altKey, shiftKey, metaKey, ...change };
  if (keyCode !== undefined && out.keyCode === undefined) out.keyCode = keyCode;
  // A DOM event says Caps Lock's and AltGr's states by `getModifierState`, a copy by its fields.
  const modifiers = (e as { getModifierState?: (key: string) => boolean }).getModifierState;
  const state = (name: string) => (typeof modifiers === 'function' ? modifiers.call(e, name) : undefined);
  const capsLock = e.capsLock ?? state('CapsLock');
  if (capsLock !== undefined && out.capsLock === undefined) out.capsLock = capsLock;
  const altGraph = e.altGraph ?? state('AltGraph');
  if (altGraph !== undefined && out.altGraph === undefined) out.altGraph = altGraph;
  return out;
}

const META_TO_CONTROL: Readonly<Record<string, string>> = {
  MetaLeft: 'ControlLeft',
  MetaRight: 'ControlRight',
};

export class KeyFilter {
  readonly #out: FilterOutputs;
  readonly #timers: Timers;
  readonly #options: FilterOptions;
  /** A Windows `ControlLeft` keydown kept back, and its timer. */
  #pending: { e: KeyLike; at: number; timer: unknown } | null = null;
  /** The Control of an AltGr: its repeats and keyup send nothing. */
  #altGrControl = false;
  /** An `AltRight` that went as AltGr: its repeats and keyup go as `AltGraph` too. */
  #altGr = false;
  /** The Meta keys whose keydown went as Control. */
  readonly #remapped = new Set<string>();
  /** Keys whose keydown went out and whose keyup hasn't, oldest first: their own `code` as the
   * event had it, and the event that went. */
  #held: { code: string; e: KeyLike }[] = [];

  constructor(out: FilterOutputs, timers: Timers, options: FilterOptions) {
    this.#out = out;
    this.#timers = timers;
    this.#options = options;
  }

  /** A keydown: true if its default must be prevented. */
  keydown(e: FilterKey): boolean {
    if (this.#options.windows) {
      if (e.code === 'ControlLeft') {
        // AltGr's Control, repeating: nothing.
        if (this.#altGrControl || this.#pending !== null) return true;
        // A ControlLeft that went out and is still held: its repeats aren't kept back.
        if (!this.#holds('ControlLeft')) {
          const timer = this.#timers.setTimeout(() => this.#flush(), ALTGR_HOLD_MS);
          this.#pending = { e: copy(e), at: e.timeStamp, timer };
          return true;
        }
      }
      const pending = this.#pending;
      if (pending !== null) {
        if (e.code === 'AltRight' && Math.abs(e.timeStamp - pending.at) <= ALTGR_PAIR_MS) {
          this.#timers.clearTimeout(pending.timer);
          this.#pending = null;
          this.#altGrControl = true;
          this.#altGr = true;
        } else {
          this.#flush();
        }
      }
    }
    return this.#down(e);
  }

  /** A keyup: true if its default must be prevented. */
  keyup(e: FilterKey): boolean {
    if (this.#options.windows) {
      if (e.code === 'ControlLeft' && this.#altGrControl) {
        this.#altGrControl = false;
        return true;
      }
      this.#flush();
    }
    return this.#up(e);
  }

  /** A pointer button or wheel event is about to go: a Control kept back goes first, in order. */
  beforePointer(): void {
    this.#flush();
  }

  /** The desktop lost the keyboard (the caller then releases what is held): a Control kept back
   * is never sent, and nothing is held any more. */
  blur(): void {
    if (this.#pending !== null) this.#timers.clearTimeout(this.#pending.timer);
    this.#pending = null;
    this.#altGrControl = false;
    this.#altGr = false;
    this.#remapped.clear();
    this.#held = [];
  }

  /** Sends the Control kept back, if one is. */
  #flush(): void {
    const pending = this.#pending;
    if (pending === null) return;
    this.#pending = null;
    this.#timers.clearTimeout(pending.timer);
    this.#down(pending.e);
  }

  /** A keydown that goes: remapped, recorded, sent. */
  #down(e: KeyLike): boolean {
    const own = e.code;
    const held = this.#holds(own);
    let out = copy(e);
    if (own === 'AltRight' && this.#altGr) out = copy(e, { key: 'AltGraph' });
    const control = META_TO_CONTROL[own];
    if (control !== undefined) {
      // A repeat keeps its first press's choice.
      const remap = held ? this.#remapped.has(own) : this.#options.cmdCtrl();
      if (remap) {
        this.#remapped.add(own);
        out = copy(e, { code: control, key: 'Control' });
      } else {
        this.#remapped.delete(own);
      }
    }
    if (!held) this.#held.push({ code: own, e: out });
    return this.#out.keydown(out);
  }

  /** A keyup that goes: as its keydown went, after Mac's missing releases. */
  #up(e: KeyLike): boolean {
    const own = e.code;
    let out = copy(e);
    if (own === 'AltRight' && this.#altGr) {
      this.#altGr = false;
      out = copy(e, { key: 'AltGraph' });
    }
    const control = META_TO_CONTROL[own];
    if (control !== undefined) {
      if (this.#remapped.delete(own)) out = copy(e, { code: control, key: 'Control' });
      if (this.#options.apple) this.#releaseAfter(own);
    }
    this.#held = this.#held.filter((h) => h.code !== own);
    return this.#out.keyup(out);
  }

  /** Whether a keydown of `code` went out and its keyup hasn't. */
  #holds(code: string): boolean {
    return this.#held.some((h) => h.code === code);
  }

  /** Releases, newest first, every key other than a Meta pressed after `meta`'s keydown and still
   * held; without that keydown, every one pressed with Cmd down. */
  #releaseAfter(meta: string): void {
    const at = this.#held.findIndex((h) => h.code === meta);
    const under = (h: { code: string; e: KeyLike }, k: number) =>
      META_TO_CONTROL[h.code] === undefined && (at < 0 ? h.e.metaKey : k > at);
    const after = this.#held.filter(under).reverse();
    this.#held = this.#held.filter((h, k) => !under(h, k));
    for (const h of after) {
      if (h.code === 'AltRight') this.#altGr = false;
      this.#out.keyup(h.e);
    }
  }
}
