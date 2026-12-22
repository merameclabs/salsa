// T3's on-screen echo for a key sent without a number (`echo_ms`,
// `echo_onscreen_ms`). On a short round trip the controller numbers no key,
// so typeahead makes no prediction for it, and has
// nothing to time its echo by. This watches for it instead: a printable key typed at the end of the
// cursor's row is expected in the cell after the last one watched (the cursor's, when none is),
// and the first applied diff after which that cell shows its text is its echo. Pure: the page
// feeds it the keys it sends unnumbered, and the screen after each diff.

import type { ScreenView } from './typeahead.ts';

/** Keys that type nothing, and leave the watch as it is. */
const INERT_KEYS: ReadonlySet<string> = new Set(['Shift', 'Control', 'Alt', 'AltGraph', 'Meta', 'CapsLock', 'NumLock', 'ScrollLock', 'Fn', 'Dead']);

/** The most keys watched at once: a program that doesn't echo leaves them unanswered. */
export const ECHO_WATCH_MAX = 64;

/** A key the watch was told about: its text, or none for a key that isn't plain. */
export interface WatchedKey {
  key: string;
  ctrl: boolean;
  alt: boolean;
  meta: boolean;
}

interface Watched<K> {
  col: number;
  row: number;
  text: string;
  key: K;
}

/** Whether `key` is one printable character (ASCII or Latin-1), not a blank. */
function printable(key: string): boolean {
  const cp = key.codePointAt(0);
  if (cp === undefined || String.fromCodePoint(cp) !== key) return false;
  return (cp > 0x20 && cp <= 0x7e) || (cp > 0xa0 && cp <= 0xff && cp !== 0xad);
}

export class EchoWatch<K> {
  #watched: Watched<K>[] = [];

  /** The keys whose echo is still awaited. */
  get pending(): number {
    return this.#watched.length;
  }

  /**
   * A key the controller sent without a number. A printable one at the end of the row is watched
   * for (returns true), carrying `key` back when it is echoed; any other ends the run of keys
   * whose cells are known, and drops what is watched.
   */
  key(k: WatchedKey, screen: ScreenView, key: K): boolean {
    if (INERT_KEYS.has(k.key)) return false;
    const last = this.#watched.at(-1);
    const at = last === undefined ? { col: screen.cursor.x, row: screen.cursor.y } : { col: last.col + 1, row: last.row };
    const plain = !k.ctrl && !k.alt && !k.meta && printable(k.key);
    if (!plain || at.col > screen.cols - 2 || !this.#restBlank(screen, at.row, at.col) || this.#watched.length >= ECHO_WATCH_MAX) {
      this.reset();
      return false;
    }
    this.#watched.push({ ...at, text: k.key, key });
    return true;
  }

  /**
   * A diff was applied. Returns the keys whose cell now shows their text, oldest first, and stops
   * watching them. A disruption (a scroll, a full diff, a new geometry or screen) drops the rest.
   */
  diff(screen: ScreenView, disrupted: boolean): K[] {
    const echoed = this.#watched.filter((w) => screen.cellText(w.col, w.row) === w.text);
    this.#watched = disrupted ? [] : this.#watched.filter((w) => !echoed.includes(w));
    return echoed.map((w) => w.key);
  }

  /** Stops watching every key. */
  reset(): void {
    this.#watched = [];
  }

  #restBlank(screen: ScreenView, row: number, col: number): boolean {
    for (let x = col; x < screen.cols; x++) {
      const t = screen.cellText(x, row);
      if (t !== '' && t !== ' ') return false;
    }
    return true;
  }
}
