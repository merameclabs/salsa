// A terminal's or an agent's recording, played from its asciicast:
// the old page's player's engine, moved here. It reads the cast once, through its
// host's source, and plays it in a ghostty-web terminal of the cast's size, on its own WASM
// instance.
//
// - States: `idle`, then `loading`, then `ready` at position 0 with an empty screen, or `error`.
//   Play goes to `playing`, which applies each event at its time divided by the speed and reaches
//   `ended` at the last one; Pause goes to `paused`; Play from `ended` starts again at 0.
// - Seeking builds a new terminal and applies every event up to the new position at once, then
//   keeps playing or stays paused. A new terminal, not `reset()`: a WASM instance faults after a
//   few thousand terminals, and dragging a seek bar seeks often.
// - Events: `o` is written to the terminal, `r` resizes it; `i` and `m` change nothing.
// - A new theme (`setTheme`) redraws the shown terminal in it at once (emulator.ts's `Recolor`),
//   and a seek's new terminal is made in it.
// - Display-only: the terminal takes no input (`disableStdin`) and opens no link (its link
//   providers are removed); the engine sends nothing anywhere; every text is set as text.

import {
  EMULATOR_INIT,
  Recolor,
  SCROLLBACK_LINES,
  disableLinks,
  installBlackBackground,
  installEdgeSelection,
  installRecolor,
  installShadowSelection,
  installWasmConfig,
  newGhostty,
  repaint,
  scrollbackBytes,
  wasmConfig,
} from '../emulator.ts';
import { Terminal } from '../ghostty.ts';
import { visibleLines } from '../screen-text.ts';
import { installStillRender } from '../still.ts';
import { ghosttyTheme } from '../theme.ts';
import { type Cast, parseCast, resizeOf } from './asciicast.ts';
import { type Engine, type EngineHost, PlayerError, SPEEDS, type PlayerSpeed } from './engine.ts';

export class CastEngine implements Engine {
  readonly #box: HTMLElement;
  readonly #host: EngineHost;
  readonly #module: () => Promise<WebAssembly.Module>;
  readonly #read: (signal: AbortSignal) => Promise<Response>;
  readonly #abort = new AbortController();
  #cast: Cast | null = null;
  #term: Terminal | null = null;
  /** Where playback is, in milliseconds of the recording. */
  #position = 0;
  /** The next event to apply. */
  #next = 0;
  #speed: PlayerSpeed = 1;
  /** While playing: the position and the clock when it was there. */
  #anchor = { position: 0, wall: 0 };
  #frame: number | null = null;
  /** A seek's terminal is being built; the newest target waits here. */
  #building = false;
  #seekTo: number | null = null;
  #disposed = false;
  /** The terminal's colours, as `DEFAULT_THEME`'s values. */
  #theme: readonly number[];
  /** The theme the shown terminal's emulator was made with. */
  #built: readonly number[];
  /** Draws the emulator's colours in the theme now. */
  readonly #recolor = new Recolor();

  constructor(
    box: HTMLElement,
    host: EngineHost,
    module: () => Promise<WebAssembly.Module>,
    read: (signal: AbortSignal) => Promise<Response>,
    theme: readonly number[],
  ) {
    this.#theme = theme;
    this.#built = theme;
    this.#box = box;
    this.#host = host;
    this.#module = module;
    this.#read = read;
  }

  /** Reads the cast once and builds the empty terminal: `ready`, or `error`. */
  async load(): Promise<void> {
    this.#host.state('loading');
    let text: string;
    try {
      const response = await this.#read(this.#abort.signal);
      text = await response.text();
    } catch (e) {
      this.#host.fail(e);
      return;
    }
    if (this.#disposed) return;
    try {
      this.#cast = parseCast(text);
    } catch (e) {
      this.#host.fail(new PlayerError('invalid_cast', e instanceof Error ? e.message : String(e)));
      return;
    }
    try {
      await this.#build();
    } catch (e) {
      this.#host.fail(e);
      return;
    }
    if (this.#disposed) return;
    this.#host.state('ready');
    this.#host.time();
  }

  get position(): number {
    return this.#position;
  }

  /** The last event's time, in milliseconds. */
  get duration(): number {
    return this.#cast?.events.at(-1)?.ms ?? 0;
  }

  get presented(): number {
    return 0;
  }

  /** Draws the recording in `theme` (as `DEFAULT_THEME`'s values) from now on. */
  setTheme(theme: readonly number[]): void {
    this.#theme = theme;
    const t = this.#term;
    if (t === null || t.renderer === undefined) return;
    this.#recolor.set(this.#built, theme);
    t.renderer.setTheme(ghosttyTheme(theme));
    repaint(t);
  }

  /** The terminal shown, for the app's test hook (its selection); null before `load()`. */
  get terminal(): Terminal | null {
    return this.#term;
  }

  /** The visible rows, each right-trimmed. */
  screenText(): string[] {
    const t = this.#term;
    const wasm = t?.wasmTerm;
    return t === null || wasm === undefined ? [] : visibleLines(wasm, t.cols, t.rows);
  }

  play(): void {
    const state = this.#host.current();
    if (this.#cast === null || state === 'loading' || state === 'error' || state === 'playing') return;
    if (state === 'ended') {
      this.#host.state('playing');
      this.seek(0);
      return;
    }
    this.#anchor = { position: this.#position, wall: performance.now() };
    this.#host.state('playing');
    this.#schedule();
  }

  pause(): void {
    if (this.#host.current() !== 'playing') return;
    this.#position = this.#now();
    this.#cancel();
    this.#host.state('paused');
    this.#host.time();
  }

  get speed(): PlayerSpeed {
    return this.#speed;
  }

  set speed(speed: PlayerSpeed) {
    if (!SPEEDS.includes(speed)) return;
    if (this.#host.current() === 'playing') this.#anchor = { position: this.#now(), wall: performance.now() };
    this.#speed = speed;
  }

  /** Shows the screen at `ms`: a new terminal with every event up to it applied. Playing goes on
   * playing from there; otherwise the player is paused there. */
  seek(ms: number): void {
    const state = this.#host.current();
    if (this.#cast === null || state === 'loading' || state === 'error' || state === 'idle') return;
    const target = Math.max(0, Math.min(this.duration, ms));
    this.#seekTo = target;
    this.#position = target;
    if (state !== 'playing') this.#host.state('paused');
    this.#host.time();
    if (!this.#building) void this.#rebuild();
  }

  dispose(): void {
    this.#disposed = true;
    this.#abort.abort();
    this.#cancel();
    this.#term?.dispose();
    this.#term = null;
    this.#box.replaceChildren();
  }

  async #rebuild(): Promise<void> {
    this.#building = true;
    this.#cancel();
    try {
      while (this.#seekTo !== null) {
        const target = this.#seekTo;
        this.#seekTo = null;
        await this.#build();
        if (this.#disposed) return;
        if (this.#seekTo !== null) continue;
        this.#next = 0;
        this.#apply(target);
        this.#position = target;
      }
    } catch (e) {
      this.#host.fail(e);
      return;
    } finally {
      this.#building = false;
    }
    if (this.#host.current() === 'playing') {
      this.#anchor = { position: this.#position, wall: performance.now() };
      this.#schedule();
    }
    this.#host.time();
  }

  /** A new terminal at the cast's size, replacing the shown one. */
  async #build(): Promise<void> {
    const cast = this.#cast!;
    const g = await newGhostty(await this.#module());
    if (this.#disposed) return;
    const built = this.#theme;
    const t = new Terminal({
      ghostty: g,
      cols: cast.header.width,
      rows: cast.header.height,
      fontSize: 14,
      cursorBlink: false,
      scrollback: SCROLLBACK_LINES,
      disableStdin: true,
      theme: ghosttyTheme(built),
    });
    installWasmConfig(t, () => wasmConfig(built, scrollbackBytes(SCROLLBACK_LINES, t.cols)));
    const previous = this.#term;
    this.#term = null;
    previous?.dispose();
    // ghostty-web's open() makes its box a focusable text field, adds a textarea to the tab order
    // and takes the focus: a recording takes no input, so those go, and the focus goes back. Its box
    // takes none itself, which would scroll the page to the player.
    const active = document.activeElement;
    const screen = document.createElement('div');
    screen.focus = () => {};
    this.#box.replaceChildren(screen);
    t.open(screen);
    for (const name of ['tabindex', 'contenteditable', 'role', 'aria-label', 'aria-multiline']) screen.removeAttribute(name);
    for (const field of screen.querySelectorAll('textarea')) {
      field.tabIndex = -1;
      field.setAttribute('aria-hidden', 'true');
    }
    if (active instanceof HTMLElement && document.activeElement !== active) active.focus({ preventScroll: true });
    disableLinks(t);
    if (t.renderer !== undefined) {
      installStillRender(t.renderer);
      installBlackBackground(t.renderer);
      installRecolor(t.renderer, this.#recolor);
    }
    // A drag over its text selects and copies it, as in a live terminal, and stays highlighted
    // after the button is released in a shadow root (`<salsa-player>`'s).
    installEdgeSelection(t);
    installShadowSelection(t);
    // Its canvas is the screen an embedder styles (`::part(screen)`).
    for (const canvas of this.#box.querySelectorAll('canvas')) canvas.setAttribute('part', 'screen');
    // Grapheme clustering off, as in the gateway's engine and the live page.
    t.write(EMULATOR_INIT);
    this.#built = built;
    this.#recolor.set(built, built);
    this.#term = t;
    // A theme set while it was being made.
    if (this.#theme !== built) this.setTheme(this.#theme);
  }

  /** Applies every event up to `ms` not yet applied: the output in as few writes as resizes
   * allow. */
  #apply(ms: number): void {
    const t = this.#term;
    const events = this.#cast?.events;
    if (t === null || events === undefined) return;
    let text = '';
    let wrote = false;
    const flush = () => {
      if (text !== '') t.write(text);
      wrote ||= text !== '';
      text = '';
    };
    while (this.#next < events.length && events[this.#next]!.ms <= ms) {
      const e = events[this.#next]!;
      this.#next += 1;
      if (e.code === 'o') {
        text += e.data;
      } else if (e.code === 'r') {
        const size = resizeOf(e.data);
        if (size !== null) {
          flush();
          t.resize(size.cols, size.rows);
        }
      }
    }
    flush();
    if (wrote) this.#follow(t);
  }

  /** Scrolls the recording's box, where it is shorter than the screen, to show the row the output
   * reached: what happened at the position is there, not on the screen's first rows. */
  #follow(t: Terminal): void {
    const box = this.#box.parentElement;
    const canvas = this.#box.querySelector('canvas');
    const row = t.wasmTerm?.getCursor().y;
    if (box === null || canvas === null || row === undefined) return;
    const height = canvas.clientHeight / t.rows;
    const top = canvas.getBoundingClientRect().top - box.getBoundingClientRect().top + box.scrollTop + row * height;
    if (top < box.scrollTop) box.scrollTop = row === 0 ? 0 : top;
    else if (top + height > box.scrollTop + box.clientHeight) box.scrollTop = top + height - box.clientHeight;
  }

  /** The position now, while playing. */
  #now(): number {
    return Math.min(this.duration, this.#anchor.position + (performance.now() - this.#anchor.wall) * this.#speed);
  }

  #schedule(): void {
    this.#frame ??= requestAnimationFrame(() => this.#tick());
  }

  #cancel(): void {
    if (this.#frame !== null) cancelAnimationFrame(this.#frame);
    this.#frame = null;
  }

  #tick(): void {
    this.#frame = null;
    if (this.#host.current() !== 'playing' || this.#building || this.#disposed) return;
    this.#position = this.#now();
    this.#apply(this.#position);
    const events = this.#cast?.events ?? [];
    if (this.#next >= events.length) {
      this.#position = this.duration;
      this.#host.state('ended');
      this.#host.time();
    } else {
      this.#schedule();
      this.#host.time();
    }
  }
}
