// Screen-reader mode, toggled by the user and remembered in localStorage.
//
// - A visually hidden mirror lists the terminal's rows (`role="list"`), rewritten after diffs at
//   most every 100 ms, so a screen reader's browse or review mode can read them line by line.
// - A visually hidden `aria-live` log announces new output, 100 ms after the first change since
//   the last announcement: for each line (numbered absolutely, so a scroll doesn't renumber it)
//   whose text changed, the new suffix if the old text is a prefix of it, else the whole line,
//   plus the lines that scrolled off unseen meanwhile, top to bottom. Characters the user typed
//   in the last 5 s aren't spoken again when the echo arrives; they are kept in memory only.
// - An announcement is at most 2000 characters, and a flood reads only as many scrolled lines
//   as that holds. The canvas is hidden from assistive technology while the mode is on.
//
// `Announcer` is the pure part, unit-tested; `ScreenReader` is its DOM.

/** The longest announcement, in characters. */
export const ANNOUNCE_CAP = 2000;
/** How long a typed character waits for its echo. */
export const TYPED_MS = 5000;
/** The announcements the live region keeps. */
export const LIVE_KEEP = 50;
/** The mirror's rows are rewritten at most this often, and an announcement waits this long. */
export const UPDATE_MS = 100;
/** `localStorage`'s key, and its value while the mode is on. */
export const STORAGE_KEY = 'salsa.screenReader';

/** What the announcer reads from the emulator. */
export interface ReaderSource {
  /** Lines that have scrolled off the primary screen so far: the first visible line's number. */
  scrolled: number;
  alt: boolean;
  /** The visible rows, right-trimmed. */
  rows: string[];
  /** Scrolled-off line `n` (absolute), right-trimmed, or null once the scrollback dropped it. */
  scrollbackLine(n: number): string | null;
}

/** What an announcement adds for a line: its new suffix, or all of it. */
function added(old: string | undefined, text: string): string {
  if (old === undefined) return text;
  return text.startsWith(old) ? text.slice(old.length) : text;
}

export class Announcer {
  /** What was last announced for each primary-screen line, by absolute number. */
  #primary = new Map<number, string>();
  /** …and for each alternate-screen row. */
  #alt = new Map<number, string>();
  /** The first visible line's number at the last announcement. */
  #scrolled = 0;
  /** Printable characters typed in the last `TYPED_MS`, oldest first. */
  #typed: { ch: string; at: number }[] = [];

  /** Takes the screen as already announced (the mode just turned on, or a new terminal). */
  prime(src: ReaderSource): void {
    this.#primary.clear();
    this.#alt.clear();
    this.#scrolled = src.scrolled;
    const lines = src.alt ? this.#alt : this.#primary;
    src.rows.forEach((text, y) => lines.set(src.alt ? y : src.scrolled + y, text));
  }

  /** The user typed a printable character. */
  typed(ch: string, now: number): void {
    // Dropped as `announce` would drop them, so they don't pile up while the mode is off.
    while (this.#typed[0] !== undefined && now - this.#typed[0].at > TYPED_MS) this.#typed.shift();
    this.#typed.push({ ch, at: now });
  }

  /** The announcement for what changed since the last one ('' for nothing), as spoken. */
  announce(src: ReaderSource, now: number): string {
    const lines = src.alt ? this.#alt : this.#primary;
    const visible: string[] = [];
    src.rows.forEach((text, y) => {
      const n = src.alt ? y : src.scrolled + y;
      const piece = added(lines.get(n), text);
      if (piece !== '') visible.push(piece);
      lines.set(n, text);
    });
    // Lines that scrolled off since the last announcement, newest first, as many as fit.
    const scrolled: string[] = [];
    if (!src.alt) {
      let room = ANNOUNCE_CAP - visible.reduce((sum, p) => sum + p.length + 1, 0);
      for (let n = src.scrolled - 1; n >= this.#scrolled; n--) {
        const text = src.scrollbackLine(n);
        if (text === null) break;
        const piece = added(this.#primary.get(n), text);
        if (piece === '') continue;
        if (piece.length + 1 > room) break;
        scrolled.push(piece);
        room -= piece.length + 1;
      }
      scrolled.reverse();
      for (const n of [...this.#primary.keys()]) if (n < src.scrolled) this.#primary.delete(n);
      this.#scrolled = src.scrolled;
    }
    let text = [...scrolled, ...visible].join('\n');
    // The echo of what the user typed isn't spoken twice. Spaces it follows (the prompt's) are
    // skipped.
    this.#typed = this.#typed.filter((t) => now - t.at <= TYPED_MS);
    for (let head = this.#typed[0]; head !== undefined; head = this.#typed[0]) {
      if (head.ch !== ' ') text = text.replace(/^ +/, '');
      if (!text.startsWith(head.ch)) break;
      text = text.slice(head.ch.length);
      this.#typed.shift();
    }
    if (text.length > ANNOUNCE_CAP) text = `${text.slice(0, ANNOUNCE_CAP - 1)}…`;
    return text.trim() === '' ? '' : text;
  }
}

/** The DOM: the toggle, the live region, the mirror, and the canvas's `aria-hidden`. With no
 * toggle (an embedder's session), the host sets `on`, and nothing is remembered. */
export class ScreenReader {
  readonly #toggle: HTMLButtonElement | null;
  readonly #live: HTMLElement;
  readonly #mirror: HTMLElement;
  readonly #source: () => ReaderSource | null;
  readonly #canvas: () => HTMLCanvasElement | null;
  readonly #announcer = new Announcer();
  #on = false;
  #lastMirror = -Infinity;
  #mirrorTimer: ReturnType<typeof setTimeout> | undefined;
  #flushTimer: ReturnType<typeof setTimeout> | undefined;

  constructor(
    toggle: HTMLButtonElement | null,
    live: HTMLElement,
    mirror: HTMLElement,
    source: () => ReaderSource | null,
    canvas: () => HTMLCanvasElement | null,
  ) {
    this.#toggle = toggle;
    this.#live = live;
    this.#mirror = mirror;
    this.#source = source;
    this.#canvas = canvas;
    if (toggle === null) return;
    toggle.addEventListener('click', () => this.#set(!this.#on, true));
    let stored: string | null = null;
    try {
      stored = localStorage.getItem(STORAGE_KEY);
    } catch {
      // Storage refused: the mode starts off.
    }
    this.#set(stored === 'on', false);
  }

  /** Whether the mode is on. */
  get on(): boolean {
    return this.#on;
  }

  /** The host's switch (no toggle): not remembered. */
  set on(on: boolean) {
    if (on !== this.#on) this.#set(on, false);
  }

  #set(on: boolean, remember: boolean): void {
    this.#on = on;
    this.#toggle?.setAttribute('aria-pressed', String(on));
    if (remember) {
      try {
        if (on) localStorage.setItem(STORAGE_KEY, 'on');
        else localStorage.removeItem(STORAGE_KEY);
      } catch {
        // Not remembered.
      }
    }
    clearTimeout(this.#mirrorTimer);
    clearTimeout(this.#flushTimer);
    this.#mirrorTimer = undefined;
    this.#flushTimer = undefined;
    if (on) {
      this.terminalChanged();
    } else {
      this.#mirror.replaceChildren();
      this.#canvas()?.removeAttribute('aria-hidden');
    }
  }

  /** A new terminal: hide its canvas, list its rows, and take its screen as announced. */
  terminalChanged(): void {
    if (!this.#on) return;
    this.#canvas()?.setAttribute('aria-hidden', 'true');
    const src = this.#source();
    if (src !== null) this.#announcer.prime(src);
    this.#updateMirror(src);
  }

  /** The user typed a printable character (kept in memory only, never in the DOM). */
  typed(ch: string): void {
    this.#announcer.typed(ch, performance.now());
  }

  /** A diff was applied. */
  changed(): void {
    if (!this.#on) return;
    const now = performance.now();
    if (this.#mirrorTimer === undefined) {
      const wait = Math.max(0, this.#lastMirror + UPDATE_MS - now);
      this.#mirrorTimer = setTimeout(() => {
        this.#mirrorTimer = undefined;
        this.#updateMirror(this.#source());
      }, wait);
    }
    this.#flushTimer ??= setTimeout(() => {
      this.#flushTimer = undefined;
      this.#flush();
    }, UPDATE_MS);
  }

  #updateMirror(src: ReaderSource | null): void {
    this.#lastMirror = performance.now();
    const rows = src?.rows ?? [];
    const items = this.#mirror.children;
    while (items.length > rows.length) items[items.length - 1]!.remove();
    rows.forEach((text, y) => {
      let item = items[y] as HTMLElement | undefined;
      if (item === undefined) {
        item = document.createElement('div');
        item.setAttribute('role', 'listitem');
        this.#mirror.append(item);
      }
      if (item.textContent !== text) item.textContent = text;
    });
  }

  #flush(): void {
    const src = this.#source();
    if (src === null) return;
    const text = this.#announcer.announce(src, performance.now());
    if (text === '') return;
    const p = document.createElement('p');
    p.textContent = text;
    this.#live.append(p);
    while (this.#live.children.length > LIVE_KEEP) this.#live.firstElementChild!.remove();
  }
}
