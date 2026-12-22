// Full screen with keyboard lock: the session panel fills the screen, and
// the keys a browser keeps for itself reach the desktop.
//
// - **Entering** (the button's click, a user gesture): `requestFullscreen` on the session panel,
//   asking for `keyboardLock: 'browser'`, which Firefox 151+ and Safari 26.4 on macOS honour and
//   Chromium ignores. Once it resolves, where `navigator.keyboard.lock` exists (Chrome, Edge), it
//   locks every key: the lock is `keyboard`. Without it the lock is `fullscreen`, the option's.
//   A refused request changes nothing but the page's notice.
// - **Leaving:** the button again, the browser's own way (holding Esc under a lock, Esc
//   otherwise), the escape chord, the session's end, or the page losing control. Whichever way it
//   ends, `fullscreenchange` unlocks the keyboard and the button reads "Full screen" again.
// - **Several in a page** (the app's workspace): each instance acts only on a full screen
//   it entered itself. Another element's full screen, beginning or ending, leaves this one's state
//   alone and never unlocks the keyboard that element's instance locked. `dispose()`
//   removes the instance's listener, so a closed session's leaves nothing behind.
// - The desktop keeps its size: the panel is black, and the desktop sits at its top left (CSS).

/** The keyboard lock in force: Chromium's `navigator.keyboard.lock()`, the fullscreen option's,
 * or none. */
export type KeyboardLockKind = 'keyboard' | 'fullscreen';

/** `navigator.keyboard`, where the browser has it (Chromium). */
interface KeyboardApi {
  lock?: (codes?: string[]) => Promise<void>;
  unlock?: () => void;
}

function keyboardApi(): KeyboardApi | undefined {
  return (navigator as { keyboard?: KeyboardApi }).keyboard;
}

export interface FullScreenHooks {
  /** Full screen began: the desktop takes the keyboard. */
  entered(): void;
  /** The browser refused full screen. */
  refused(): void;
  /** Whether the page may be in full screen now: it controls an open desktop. Asked again once
   * the request resolves, as the session may have ended, or control passed, meanwhile. */
  allowed(): boolean;
}

export class FullScreen {
  readonly #panel: Element;
  readonly #button: HTMLButtonElement | null;
  readonly #hooks: FullScreenHooks;
  readonly #listening = new AbortController();
  #lock: KeyboardLockKind | null = null;
  /** This instance put its panel in full screen, and hasn't yet seen that end. */
  #held = false;
  /** This instance holds `navigator.keyboard.lock()`, and hasn't unlocked it. */
  #locked = false;

  /** `button`, when there is one, reads "Full screen" or "Exit full screen". */
  constructor(panel: Element, button: HTMLButtonElement | null, hooks: FullScreenHooks) {
    this.#panel = panel;
    this.#button = button;
    this.#hooks = hooks;
    document.addEventListener(
      'fullscreenchange',
      () => {
        if (this.#held && !this.active) this.#ended();
      },
      { signal: this.#listening.signal },
    );
    this.#render();
  }

  /** Whether the session panel is in full screen. */
  get active(): boolean {
    return document.fullscreenElement === this.#panel;
  }

  /** The keyboard lock, while in full screen. */
  get lock(): KeyboardLockKind | null {
    return this.active ? this.#lock : null;
  }

  /** Enters full screen, from a click. */
  async enter(): Promise<void> {
    if (this.active || this.#listening.signal.aborted) return;
    const options = { navigationUI: 'hide', keyboardLock: 'browser' } as FullscreenOptions;
    try {
      await this.#panel.requestFullscreen(options);
    } catch {
      this.#hooks.refused();
      return;
    }
    this.#held = true;
    const keyboard = keyboardApi();
    let lock: KeyboardLockKind = 'fullscreen';
    if (typeof keyboard?.lock === 'function') {
      try {
        await keyboard.lock();
        this.#locked = true;
        lock = 'keyboard';
      } catch {
        // Locked by the option, if the browser honours it.
      }
    }
    // Full screen may have ended while the lock was being taken, or the session with it (whose
    // own exit came too early to see the panel in full screen), or the instance been disposed.
    if (!this.active) {
      this.#ended();
      return;
    }
    if (this.#listening.signal.aborted || !this.#hooks.allowed()) {
      await this.exit();
      return;
    }
    this.#lock = lock;
    this.#render();
    this.#hooks.entered();
  }

  /** Leaves full screen, if the panel is in it. */
  async exit(): Promise<void> {
    if (!this.active) return;
    try {
      await document.exitFullscreen();
    } catch {
      // Already leaving.
    }
    this.#ended();
  }

  /** Ends the full screen, if this panel is in it, and stops listening: the instance is done. */
  dispose(): void {
    void this.exit();
    this.#listening.abort();
  }

  /** This instance's full screen ended, however: the keyboard lock it took is let go. Another
   * element's full screen, in force now, owns the lock, and keeps it. */
  #ended(): void {
    if (this.#locked && document.fullscreenElement === null) keyboardApi()?.unlock?.();
    this.#locked = false;
    this.#held = false;
    this.#lock = null;
    this.#render();
  }

  #render(): void {
    if (this.#button === null) return;
    const on = this.active;
    const text = on ? 'Exit full screen' : 'Full screen';
    if (this.#button.textContent !== text) this.#button.textContent = text;
    this.#button.setAttribute('aria-pressed', String(on));
  }
}
