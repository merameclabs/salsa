// A terminal session: ghostty-web in the container the host gives it.
//
// The gateway runs the authoritative terminal. This emulator only applies its diffs, at the
// gateway's geometry: it resizes when a diff starts a new epoch and never reflows on its own.
// Keys, IME text and pastes are captured here and sent as `Key` and `Paste`; ghostty-web's own
// input path is disabled (`disableStdin`), so it sends nothing. While the program tracks the
// mouse (`Modes`), the controller's clicks, motion and wheel go to it as `Mouse`, unless Shift is
// held; on the alternate screen the wheel sends arrow keys. Text with the blink attribute blinks
// (blink.ts), which ghostty-web draws steadily.
//
// Each terminal runs on its own WASM instance with exact colours (emulator.ts). A program's
// colour changes arrive resolved into the cells, plus `Diff.colors` for the renderer's default
// colours. If the emulator throws on a diff, the session replaces it and resyncs from a full diff.
//
// While it controls a session it numbers the keys and pastes it sends (`seq`) when typeahead asks
// (above 8 ms of round trip), and runs typeahead (typeahead.ts): above 16 ms, a predicted
// character is drawn on an overlay (overlay.ts) in the keydown handler itself, underlined until
// the gateway confirms it. Screen-reader mode (screen-reader.ts) mirrors the rows and announces new output, where the host
// gives it its elements (Salsa's page does).
//
// `ready` fires at the first animation frame that draws a cell that isn't blank, after an open or
// a join.
//
// The terminal is drawn from the link's animation frames, which run only when asked for: at a
// diff, and when ghostty-web's own state changes what is shown (its cursor's blink, a scroll, a
// selection, a link under the pointer; emulator.ts's `ownRenderLoop`, still.ts). A terminal
// nobody types at asks the browser for no frame but its cursor's blink, and a key asks for none:
// its echo's diff does (a frame asked for in the key's own handler would have Chrome hold the
// page's message tasks, the worker's wake among them, until that frame was drawn: net/ring.ts).

import { compiledWasm } from './assets.ts';
import { parseChord, terminalKey } from './chord.ts';
import {
  EMULATOR_INIT,
  Recolor,
  SCROLLBACK_LINES,
  installBlackBackground,
  installEdgeSelection,
  installRecolor,
  installShadowSelection,
  installWasmConfig,
  newGhostty,
  oneScreenCopy,
  oneViewportRead,
  ownRenderLoop,
  repaint,
  scrollbackBytes,
  shownBg,
  shownFg,
  wasmConfig,
  writesNoCell,
} from './emulator.ts';
import { installTextBlink } from './blink.ts';
import { type TerminalGap, gapAt, markerCount, markerLine } from './gaps.ts';
import { deepActive, focusIsFree, startingControl } from './focus.ts';
import { type GhosttyCell, Terminal } from './ghostty.ts';
import type { AppearanceState, DiffUpdate, FromWorker, KeyInput, ModesState, MouseInput, NetState, SessionState } from './net/protocol.ts';
import type { HeldAck } from './net/still-ack.ts';
import { isEscapeChord } from './compose.ts';
import { Overlay, echoShown } from './overlay.ts';
import { type ReaderSource, ScreenReader } from './screen-reader.ts';
import { cellText, scrollbackLine, viewportCells, visibleLines } from './screen-text.ts';
import { SalsaSession, type SessionEventMap, type SessionInternals, type SessionOptions, type TerminalSize } from './session.ts';
import { KeyAction, Mods, MouseAction, MouseButton } from './swp/index.ts';
import { installStillRender } from './still.ts';
import type { TerminalTheme } from './terminal-theme.ts';
import { css, ghosttyTheme, themeValues } from './theme.ts';
import { EchoWatch } from './echo-watch.ts';
import { type ScreenView, Typeahead } from './typeahead.ts';

/** After a diff the cursor is shown, and doesn't blink, for this long: about one blink. While a
 * person types, or a program writes, the cursor stays where the eye follows it, as a desktop's
 * terminal keeps it; left alone, it blinks again. */
const CURSOR_STEADY_MS = 600;
/** While a prediction is outstanding, a frame is asked for this often: one whose echo never
 * comes expires at a frame (typeahead.ts: after two seconds at least). */
const EXPIRY_LOOK_MS = 250;
/** Resizes are sent once the window has stopped changing for this long. */
const RESIZE_DEBOUNCE_MS = 100;
/** The fewest columns asked for, and the width kept clear at the right for ghostty-web's scrollbar. */
const MIN_COLS = 2;
const SCROLLBAR_PX = 15;
/** The most keys whose timings are kept (the test hook's `t3()`). */
const T3_KEYS = 1000;
/** The most terminal paints kept (the test hook's `terminalPaints()`). */
const TERMINAL_PAINTS = 1000;
/** A terminal session's options: a session's, and its colours. */
export interface TerminalSessionOptions extends SessionOptions {
  /** The terminal's colours, which the gateway also answers a program's colour queries from; by
   * default Salsa's. `setTheme()` changes them. */
  readonly theme?: TerminalTheme;
}

/** A key's timings (the test hook's `t3()`): a predicted key's, or the echo of one sent
 * without a number (echo-watch.ts), which has no `seq` and is never shown. */
export interface T3Key {
  seq?: number;
  key_ms: number;
  shown_ms?: number;
  frame_ms?: number;
  frames?: number;
  echo_ms?: number;
  echo_frame_ms?: number;
}

/** An animation frame that drew a diff: when, and whether a cell showed something. */
export interface TerminalPaint {
  at: number;
  non_blank: boolean;
}

export type { TerminalGap } from './gaps.ts';

/** A click on a skipped-lines marker: the session's recording, and the gap
 * the marker stands for; `first` null when it matches no gap the session received. */
export interface GapDetail {
  readonly recording: string;
  readonly first: number | null;
  readonly count: number;
}

/** A terminal session's events: a session's, and a click on a skipped-lines marker. */
export interface TerminalEventMap extends SessionEventMap<TerminalSize> {
  gap: CustomEvent<GapDetail>;
}

/** A terminal session's internal options: the session's (the page that drove its own terminal,
 * with its hooks and its screen-reader toggle, is gone, and its options with it). */
export type TerminalInternals = SessionInternals;

/** `MouseEvent.button` as an SWP button. */
const BUTTONS: Record<number, number> = {
  0: MouseButton.left,
  1: MouseButton.middle,
  2: MouseButton.right,
  3: MouseButton.back,
  4: MouseButton.forward,
};

/** The modifiers the terminal holds, by `code`, in the order they were pressed: the escape chord
 * releases them, since their keyups come after focus has left. */
const MODIFIER_KEYS: ReadonlySet<string> = new Set(['Control', 'Alt', 'Shift', 'Meta']);

function clipboardShortcut(e: KeyboardEvent): boolean {
  return ((e.ctrlKey || e.metaKey) && e.code === 'KeyV') || (e.metaKey && e.code === 'KeyC');
}

function mods(e: KeyboardEvent | MouseEvent): number {
  return (e.shiftKey ? Mods.shift : 0) | (e.altKey ? Mods.alt : 0) | (e.ctrlKey ? Mods.ctrl : 0) | (e.metaKey ? Mods.meta : 0);
}

/** What a press says but where it is, for the same press again on another element. */
function pressOf(e: MouseEvent): MouseEventInit {
  const { button, buttons, detail, ctrlKey, shiftKey, altKey, metaKey, view } = e;
  return { bubbles: true, cancelable: true, composed: true, button, buttons, detail, ctrlKey, shiftKey, altKey, metaKey, view };
}

/**
 * Whether one of the first `count` cells shows something: a row of `visibleLines` that isn't ''
 * (an empty cell and a space read as blank, a wide character's spacer as nothing), without
 * building the rows' text on every frame.
 */
function hasNonBlankCell(cells: ArrayLike<GhosttyCell>, count: number): boolean {
  const n = Math.min(count, cells.length);
  for (let i = 0; i < n; i++) {
    const c = cells[i]!;
    if (c.width !== 0 && (c.grapheme_len > 0 || (c.codepoint !== 0 && c.codepoint !== 0x20))) return true;
  }
  return false;
}

/** The longest an echo that the overlay already shows stays undrawn (`echoShown`), with no
 * other frame to draw it in. */
const ECHO_HELD_MS = 250;

/** The emulator's screen, read lazily, for typeahead. */
function screenView(t: Terminal): ScreenView | null {
  const wasm = t.wasmTerm;
  if (wasm === undefined) return null;
  let cells: GhosttyCell[] | null = null;
  let cursor: ScreenView['cursor'] | null = null;
  return {
    cols: t.cols,
    rows: t.rows,
    get cursor() {
      if (cursor === null) {
        const c = wasm.getCursor();
        cursor = { x: c.x, y: c.y, visible: Boolean(c.visible) };
      }
      return cursor;
    },
    cellText(col, row) {
      if (col < 0 || col >= t.cols || row < 0 || row >= t.rows) return '';
      cells ??= viewportCells(wasm);
      const c = cells[row * t.cols + col];
      return c === undefined ? '' : cellText(c, () => wasm.getGraphemeString(row, col));
    },
  };
}

/** The terminal's buffer: its scrollback's lines, oldest first, then its screen's rows. */
export interface TerminalBuffer {
  readonly length: number;
  line(i: number): string;
}

/** @internal `t`'s buffer, read lazily, or null before its WASM is up. (Internal: the package's
 * declarations name none of ghostty-web's types, which a host that installs it doesn't have.) */
export function terminalBuffer(t: Terminal): TerminalBuffer | null {
  const wasm = t.wasmTerm;
  if (wasm === undefined) return null;
  const scrollback = wasm.getScrollbackLength();
  let screen: string[] | null = null;
  return {
    length: scrollback + t.rows,
    line: (i) => {
      if (i < scrollback) return scrollbackLine(wasm, i) ?? '';
      screen ??= visibleLines(wasm, t.cols, t.rows);
      return screen[i - scrollback] ?? '';
    },
  };
}

/**
 * Focuses `t`'s element. Not ghostty-web's `Terminal.focus()`: that focuses the element again in a
 * 0 ms timer, and a browser runs input before timers, so on a busy page the timer can fire after
 * the person has typed on and moved the focus away, and take it back (a keyboard walk's Tab to the
 * session menu was undone ~100 ms later). The timer here focuses
 * again only if the focus has gone nowhere since, which is what the second try is for.
 */
function focusTerminal(t: Terminal): void {
  const el = t.element;
  if (el === undefined) return;
  el.focus();
  setTimeout(() => {
    const active = document.activeElement;
    if (el.isConnected && (active === null || active === document.body)) el.focus();
  }, 0);
}

export class TerminalSession extends SalsaSession<TerminalSize> {
  #term: Terminal | null = null;
  /** One turn of the terminal's render loop, while the link's frames draw it (a session with no
   * link leaves ghostty-web's own loop running). */
  #draw: (() => void) | null = null;
  /** Runs a frame's work with one read of the terminal's screen for all of it (emulator.ts). */
  #oneRead: <T>(work: () => T) => T = (work) => work();
  /** Holds the cursor steady (still.ts), while the link's frames draw the terminal. */
  #steady: ((ms: number) => void) | null = null;
  #resizeTimer: ReturnType<typeof setTimeout> | undefined;
  #expiryTimer: ReturnType<typeof setTimeout> | undefined;
  /** The size last asked of the gateway, so a resize is sent only when it changes. */
  #requested: { cols: number; rows: number } | null = null;
  readonly #view = { epoch: 0, diffs: 0, bytes: 0, lastSeq: 0, scrolled: 0 };
  /** Times the emulator crashed and was replaced. */
  #resyncs = 0;
  /** After a crash, incremental diffs are discarded until a full one arrives. */
  #awaitingFull = false;
  /** The next diff write throws (the test hook's `failNextWrite`). */
  #failNextWrite = false;
  /** The default colours last applied from `Diff.colors` (the theme's until then). */
  #colors: [number, number, number];
  /** The session's theme: foreground, background, cursor, then the palette, each 0xRRGGBB. */
  #theme: readonly number[];
  /** The theme the terminal's emulator was made with, which its cells' colours are in. */
  #built: readonly number[];
  /** Draws the emulator's colours in the theme now (`setTheme()`). */
  readonly #recolor = new Recolor();
  readonly #typeahead = new Typeahead();
  readonly #overlay = new Overlay();
  /** When a diff was written that the overlay already showed, and nothing has been drawn since:
   * the terminal's canvas is behind its emulator, under an overlay that shows the same. The
   * next frame, or the overlay's next drawing (which asks for one), brings both up to date. */
  #echoHeld: number | undefined;
  #echoTimer: ReturnType<typeof setTimeout> | undefined;
  /** The keys and pastes this session sent, numbered from 1 while it controls it. */
  #inputSeq = 0;
  readonly #t3Keys: T3Key[] = [];
  /** The keys sent without a number whose echo T3 still awaits. */
  readonly #echoWatch = new EchoWatch<T3Key>();
  /** Keys waiting for the first animation frame after their prediction was drawn or echoed. */
  readonly #awaitingFrame: T3Key[] = [];
  /** When the most recent animation frames began. */
  readonly #frameStarts: number[] = [];
  readonly #paints: TerminalPaint[] = [];
  /** A diff was written into the emulator since the last animation frame: the next one draws it. */
  #diffUnpainted = false;
  /** Every row is to be drawn in the next frame (`#repaint`). */
  #repaintDue = false;
  /** What the program asked for, from the last `Modes`. */
  #modes: ModesState = { mouse: 0, focus: false, alt_scroll: false, releases: false };
  /** The look last sent to the worker. */
  #appearance: AppearanceState | null = null;
  /** The gaps of the current terminal's diffs, oldest first. */
  #gaps: TerminalGap[] = [];
  readonly #heldModifiers = new Map<string, string>();
  /** The buttons pressed in the terminal and sent to the program, not yet released. */
  readonly #held = new Set<number>();
  /** Motion waiting for the next animation frame. */
  #motion: MouseInput | null = null;
  /** Wheel movement not yet sent, in CSS pixels. */
  readonly #wheel = { x: 0, y: 0 };
  /** Focus reports, for a program that asks for them. */
  #focused: boolean | null = null;
  /** `focus()` before the terminal was made: where the focus was then. The terminal takes it as it
   * is made if it is still there. */
  #focusAsked: { readonly at: Element | null } | null = null;
  /** The button or link that had the focus as `open()` or `join()` was called (focus.ts's
   * `startingControl`): the terminal takes the keyboard from it as it is made. */
  #startedFrom: Element | null = null;
  /** Diffs apply strictly in order, even while one waits for a new terminal. */
  #applying: Promise<void> | undefined;
  #reader: ScreenReader | null = null;
  /** An own screen-reader mode's live region and rows, kept across terminals. */
  #readerDom: HTMLElement[] = [];
  #size: TerminalSize | null = null;

  constructor(container: HTMLElement, options: TerminalSessionOptions) {
    super(container, options);
    this.#theme = Object.freeze(themeValues(options.theme));
    this.#built = this.#theme;
    this.#colors = this.#themeColors();
    // Compiled now, so the first open needn't wait; a rejection shows when a terminal is made.
    compiledWasm(this.assets.ghosttyWasm).catch(() => {});
    this.#listen();
    this.link?.onFrame((now) => this.#onFrame(now));
    const shown = () => this.#shown();
    document.addEventListener('visibilitychange', shown);
    this.onDispose(() => document.removeEventListener('visibilitychange', shown));
    shown();
  }

  // --- The public surface.

  /** The terminal's columns and rows, once it has a geometry. */
  get size(): TerminalSize | null {
    return this.#size;
  }

  /** Opens `target`: asks the ticket source, connects and sends `Open`, sized to the container. */
  open(target: string): void {
    if (typeof target !== 'string' || target === '') throw new TypeError('open() needs a target name');
    // The ticket is asked now: the `Open` waits for the terminal, whose size it carries.
    const attach = this.beginAttach(target);
    if (this.broken) return;
    this.#startedFrom = startingControl(document);
    this.openTerminal(target, attach).catch((e: unknown) => this.attachFailed(attach, e));
  }

  /** Joins the session `session` as a viewer. */
  join(session: string): void {
    if (typeof session !== 'string' || session === '') throw new TypeError('join() needs a session id');
    const attach = this.beginAttach();
    if (this.broken) return;
    this.#startedFrom = startingControl(document);
    this.create(80, 24).then(
      () => {
        if (this.current(attach)) this.link?.post({ type: 'join', sessionId: session, egress: 'v' });
      },
      (e: unknown) => this.attachFailed(attach, e),
    );
  }

  /** Gives the keyboard to the terminal; before it is made, as it is made, unless the focus has
   * moved meanwhile. */
  focus(): void {
    if (this.#term !== null) focusTerminal(this.#term);
    else this.#focusAsked = { at: document.activeElement };
  }

  /** Sends one chord as a `Key`, while the session is open and this is its controller. */
  sendKeys(chord: string): void {
    const parsed = parseChord(chord);
    if (!this.controlling()) return;
    this.#sendKey(terminalKey(parsed));
  }

  /** Pastes `text`, as a paste into the terminal does. */
  paste(text: string): void {
    this.#paste(String(text));
  }

  /** Puts `element` (default: the container) in full screen, with the keyboard locked where the
   * browser allows it. Rejects when the browser refuses. The escape chord ends it. */
  fullscreen(element: Element = this.container): Promise<void> {
    return this.enterFullscreen(element, () => true);
  }

  override addEventListener<K extends keyof TerminalEventMap>(
    type: K,
    listener: (this: TerminalSession, ev: TerminalEventMap[K]) => unknown,
    options?: boolean | AddEventListenerOptions,
  ): void;
  override addEventListener(type: string, listener: EventListenerOrEventListenerObject | null, options?: boolean | AddEventListenerOptions): void;
  override addEventListener(type: string, listener: EventListenerOrEventListenerObject | null, options?: boolean | AddEventListenerOptions): void {
    super.addEventListener(type, listener, options);
  }

  override removeEventListener<K extends keyof TerminalEventMap>(
    type: K,
    listener: (this: TerminalSession, ev: TerminalEventMap[K]) => unknown,
    options?: boolean | EventListenerOptions,
  ): void;
  override removeEventListener(type: string, listener: EventListenerOrEventListenerObject | null, options?: boolean | EventListenerOptions): void;
  override removeEventListener(type: string, listener: EventListenerOrEventListenerObject | null, options?: boolean | EventListenerOptions): void {
    super.removeEventListener(type, listener, options);
  }

  // --- Salsa's page's surface (the internal entry).

  /** @internal The emulator, while there is one. */
  get term(): Terminal | null {
    return this.#term;
  }

  /** @internal The compiled ghostty WebAssembly (the cast player uses it too). */
  get wasmModule(): Promise<WebAssembly.Module> {
    return compiledWasm(this.assets.ghosttyWasm);
  }

  /** @internal The current epoch. */
  get epoch(): number {
    return this.#view.epoch;
  }

  /** @internal The diffs applied, for the test hook. */
  get diffStats(): { diffs: number; bytes: number; lastSeq: number; resyncs: number } {
    return { diffs: this.#view.diffs, bytes: this.#view.bytes, lastSeq: this.#view.lastSeq, resyncs: this.#resyncs };
  }

  /** @internal The next diff write throws. */
  failNextWrite(): void {
    this.#failNextWrite = true;
  }

  /** @internal The renderer's default colours. */
  get colors(): [number, number, number] {
    return [...this.#colors];
  }

  /** @internal */
  get typeahead(): Typeahead {
    return this.#typeahead;
  }

  /** @internal */
  get t3Keys(): readonly T3Key[] {
    return this.#t3Keys;
  }

  /** @internal */
  get paints(): readonly TerminalPaint[] {
    return this.#paints;
  }

  /** @internal The look last sent. */
  get appearance(): AppearanceState | null {
    return this.#appearance;
  }

  /** @internal */
  get modes(): ModesState {
    return this.#modes;
  }

  /** The gaps the session received, oldest first: the lines its `--- N lines skipped ---`
   * markers stand for. */
  get gaps(): readonly TerminalGap[] {
    return this.#gaps;
  }

  /**
   * Scrolls the terminal so that the marker of `gaps[index]` shows, near the middle, and answers
   * the middle of its line in client coordinates; null when that marker isn't in the terminal's
   * buffer (it scrolled out of the scrollback, or the terminal has gone).
   */
  revealGap(index: number): { readonly x: number; readonly y: number } | null {
    const t = this.#term;
    const gaps = this.#gaps;
    const gap = gaps[index];
    const buffer = t === null ? null : terminalBuffer(t);
    if (t === null || buffer === null || gap === undefined) return null;
    // The (gaps.length - 1 - index)-th newest marker stands for `gap` when their counts agree
    // (`gapAt`'s rule, without counting the newer markers again).
    const line = markerLine(buffer, gaps.length - 1 - index);
    if (line === null || markerCount(buffer.line(line)) !== gap.count) return null;
    const scrollback = buffer.length - t.rows;
    t.scrollToLine(Math.max(0, Math.min(scrollback, scrollback - line + Math.floor(t.rows / 2))));
    const row = line - (scrollback - Math.floor(t.getViewportY()));
    const c = this.canvas();
    const height = t.renderer?.getMetrics().height;
    if (c === null || height === undefined || row < 0 || row >= t.rows) return null;
    const r = c.getBoundingClientRect();
    return { x: r.left + r.width / 2, y: r.top + (row + 0.5) * height };
  }

  /** @internal The canvas the terminal draws on: its top-left is the text area's. */
  canvas(): HTMLCanvasElement | null {
    return this.container.querySelector('canvas');
  }

  /** @internal Whether the program gets this mouse event: it tracks the mouse, and Shift isn't
   * held (Shift keeps ghostty-web's own selection and scrollback). */
  capturing(e: MouseEvent): boolean {
    return this.controlling() && this.#modes.mouse > 0 && !e.shiftKey;
  }

  /** @internal Releases the modifiers held (the escape chord's, the page's). */
  releaseModifiers(): void {
    for (const [code, key] of [...this.#heldModifiers].reverse()) this.#sendKey({ key, code, mods: 0, action: KeyAction.release });
    this.#heldModifiers.clear();
  }

  /** @internal Opens `target` (the page's open, once it has decided): makes the terminal, then
   * posts `Open` at the size the container fits, unless attachment `attach` (the session's own
   * open) was closed meanwhile. */
  async openTerminal(target: string, attach?: number): Promise<void> {
    this.#inputSeq = 0;
    const t = await this.create(80, 24);
    if (attach !== undefined && !this.current(attach)) return;
    // A container that measures 0 × 0 proposes nothing: the terminal opens at its own size. It is
    // measured as the controller's, which the opener will be: a box that isn't a controller's
    // scrolls (the elements' style), and its scrollbars would take a row or a column of the fit.
    const role = this.container.dataset['role'];
    this.container.dataset['role'] = 'controller';
    const size = this.unmeasurable() ? undefined : this.#fitting();
    if (role === undefined) delete this.container.dataset['role'];
    else this.container.dataset['role'] = role;
    const cols = size?.cols ?? t.cols;
    const rows = size?.rows ?? t.rows;
    this.#requested = { cols, rows };
    this.link?.post({ type: 'open', target, cols, rows });
  }

  /** @internal A join begins: input numbering starts again. */
  joining(): void {
    this.#inputSeq = 0;
  }

  /** @internal A terminal at `cols × rows`, on its own WASM instance, with input captured for the
   * gateway. */
  async create(cols: number, rows: number): Promise<Terminal> {
    const g = await newGhostty(await compiledWasm(this.assets.ghosttyWasm));
    this.#term?.dispose();
    this.#colors = this.#themeColors();
    const built = this.#theme;
    this.#built = built;
    this.#recolor.set(built, built);
    const container = this.container;
    container.style.background = '';
    container.replaceChildren();
    // Visible first: the fit measures the container, and a hidden element can't take focus.
    this.#view.epoch = 0;
    this.#view.diffs = 0;
    this.#view.bytes = 0;
    this.#view.lastSeq = 0;
    this.#view.scrolled = 0;
    this.#gaps = [];
    const t = new Terminal({
      ghostty: g,
      cols,
      rows,
      fontSize: 14,
      cursorBlink: true,
      scrollback: SCROLLBACK_LINES,
      disableStdin: true,
      theme: ghosttyTheme(built),
    });
    this.#term = t;
    // Exact colours, black included: `open()` and `reset()` build the WASM config from this.
    installWasmConfig(t, () => wasmConfig(built, scrollbackBytes(SCROLLBACK_LINES, t.cols)));
    // ghostty-web's `open()` ends with its `focus()`, which takes the focus at once and again in a
    // 0 ms timer, from wherever it is: the terminal takes it below, only where it may.
    const wanted = Terminal.prototype.focus;
    t.focus = () => {};
    try {
      t.open(container);
    } finally {
      t.focus = wanted;
    }
    // With a link, its frames draw the terminal, and only when one is asked for.
    const link = this.link;
    const due = link === null ? undefined : () => link.wake();
    if (t.renderer !== undefined) {
      // Under the blink, whose phase forces a render: a frame with nothing new draws nothing.
      this.#steady = installStillRender(t.renderer, due);
      installTextBlink(t.renderer, due);
      installBlackBackground(t.renderer);
      installRecolor(t.renderer, this.#recolor);
    }
    installShadowSelection(t);
    installEdgeSelection(t);
    this.#draw = due === undefined ? null : ownRenderLoop(t, due);
    if (t.wasmTerm !== undefined) {
      oneScreenCopy(t.wasmTerm);
      this.#oneRead = oneViewportRead(t.wasmTerm);
    }
    due?.();
    // ghostty-web makes the box editable, for an IME's sake, and a focused editable box has the
    // browser's own caret: never shown (the terminal draws its cursor), and never blinking, which
    // was a frame for the browser to composite twice a second (`caret-animation`, where a browser
    // has it).
    container.style.caretColor = 'transparent';
    container.style.setProperty('caret-animation', 'manual');
    // The drawing surface, for a host's `::part(screen)` (the elements' shadow root).
    this.canvas()?.setAttribute('part', 'screen');
    container.append(this.#overlay.canvas, ...this.#readerDom);
    this.resetTypeahead();
    this.#reader?.terminalChanged();
    // Grapheme clustering (mode 2027) off, as in the gateway's engine: both must lay out ZWJ
    // sequences, flags and VS16 emoji alike. A local write; diffs never carry modes.
    t.write(EMULATOR_INIT);
    // ghostty-web skips its own key handling (true), except the clipboard shortcuts, which the
    // browser turns into paste and copy events.
    t.attachCustomKeyEventHandler((e) => !clipboardShortcut(e));
    // ghostty-web takes every wheel event for its scrollback: a sideways one scrolls the box instead,
    // where the terminal is wider than it (a viewer's or a watch's).
    t.attachCustomWheelEventHandler((e) => this.#scrollSideways(e));
    // The keyboard, unless it was put elsewhere on the page (focus.ts): from nowhere, from its own
    // container, from the control that started the session while it still has it, or as
    // `focus()` asked for it, if it hasn't moved since.
    const asked = this.#focusAsked;
    const from = this.#startedFrom;
    this.#focusAsked = null;
    this.#startedFrom = null;
    if (
      (asked !== null && document.activeElement === asked.at) ||
      (from !== null && deepActive(document) === from) ||
      focusIsFree(document, container)
    ) {
      focusTerminal(t);
    }
    this.updateAppearance();
    return t;
  }

  /**
   * Changes the terminal's colours: those of a terminal
   * already shown at once, its scrollback too, and the gateway's, which draws the screen's
   * default colours and answers a program's colour queries (OSC 4/10/11/12) from them. As the
   * option `theme`: one left out, or not an opaque colour, is Salsa's (with a warning).
   */
  setTheme(theme?: TerminalTheme): void {
    const next = Object.freeze(themeValues(theme));
    const old = this.#theme;
    if (next.every((v, i) => v === old[i])) return;
    this.#theme = next;
    // A default colour a program set (OSC 10/11/12) stays, as it does in the gateway's screen.
    const c = this.#colors;
    const colors: [number, number, number] = [0, 1, 2].map((i) => (c[i] === old[i] ? next[i]! : c[i]!)) as [number, number, number];
    const t = this.#term;
    if (t === null) this.#colors = colors;
    else this.#applyColors(t, colors);
    this.updateAppearance();
  }

  /** @internal Tells the gateway the browser's look when it changes (the controller's counts). */
  updateAppearance(): void {
    const term = this.#term;
    if (term === null) return;
    const m = term.renderer?.getMetrics();
    const dpr = window.devicePixelRatio || 1;
    const cellPx: [number, number] = [Math.max(1, Math.round((m?.width ?? 9) * dpr)), Math.max(1, Math.round((m?.height ?? 18) * dpr))];
    const next: AppearanceState = { theme: [...this.#theme], cell_px: cellPx };
    const prev = this.#appearance;
    if (prev !== null && prev.cell_px[0] === next.cell_px[0] && prev.cell_px[1] === next.cell_px[1] && prev.theme.every((v, i) => v === next.theme[i])) return;
    this.#appearance = next;
    this.link?.post({ type: 'appearance', appearance: next });
  }

  /** @internal The connection's state: keys typed while reconnecting are lost, so their
   * predictions would only wait to expire. */
  netState(net: NetState): void {
    if (net.status === 'reconnecting') this.resetTypeahead();
  }

  /** @internal The session's state, applied where Salsa's page always applied it: input numbering,
   * the watch's box and the role. */
  attached(state: SessionState): void {
    this.#typeahead.setController(this.#numbering());
    // A watched job's terminal keeps the job's size for its watchers: their box scrolls instead of
    // fitting it, as a viewer's does; its lease holder's fits its box, as a controller's does (the
    // elements' style), and resizes the job.
    this.container.classList.toggle('watch', state.lease !== undefined);
    if (state.status !== 'open') this.resetTypeahead();
  }

  /** @internal The role, on the container (`data-role`). */
  role(state: SessionState): void {
    this.container.dataset['role'] = state.role ?? '';
  }

  /** @internal The session has just opened: the window may have changed size meanwhile, and a
   * focused terminal reports its focus. */
  opened(): void {
    this.#requested = null;
    this.proposeSize();
    this.#focused = null;
    if (document.activeElement instanceof Node && this.container.contains(document.activeElement)) this.#sendFocus(true);
  }

  /** @internal A diff from the worker, applied in order. */
  diff(d: DiffUpdate): void {
    const next = this.#applying === undefined ? this.#applyDiff(d) : this.#applying.then(() => this.#applyDiff(d));
    if (next === undefined) return;
    this.#applying = next;
    void next.finally(() => {
      if (this.#applying === next) this.#applying = undefined;
    });
  }

  /** @internal What the program asked for. */
  setModes(m: ModesState): void {
    this.#modes = m;
    if (m.mouse === 0) this.#held.clear();
  }

  /** @internal The smoothed round trip, for typeahead. */
  rtt(ms: number): void {
    const t = this.#typeahead;
    const was = [t.enabled, t.underline];
    t.setSrtt(ms);
    // Drawn again only when what is shown, or how, changed: a sample comes every second.
    if (was[0] !== t.enabled || was[1] !== t.underline) this.#drawOverlay();
  }

  /** Acks the worker held while no prediction could be shown (net/still-ack.ts): each judged against
   * the screen as it is, which is the screen it came to, and as of when it came, so that what
   * times a key's echo reads the same as had it come straight here. Nothing is drawn but the
   * overlay. */
  #heldAcks(acks: HeldAck[] = []): void {
    const t = this.#term;
    for (const { seq, at } of t === null ? [] : acks) {
      this.#judgePredictions(t!, { echo_ack: seq, full: false } as DiffUpdate, false, false, t!.wasmTerm?.isAlternateScreen() ?? false, true, at - performance.timeOrigin);
    }
  }


  /** @internal Text the program copied (OSC 52, allowed by policy): written to the clipboard; the
   * promise says whether it was. */
  async clipboard(text: string): Promise<boolean> {
    let written: boolean;
    try {
      await navigator.clipboard.writeText(text);
      written = true;
    } catch {
      written = false;
    }
    this.emit('clipboard', { text, written, formats: ['text'] });
    return written;
  }

  /** @internal Drops the predictions and clears the overlay. */
  resetTypeahead(): void {
    this.#typeahead.reset();
    this.#echoWatch.reset();
    this.#drawOverlay();
  }

  /** The columns and rows the container holds beside the terminal's scrollbar, or undefined before
   * the terminal's cells have a size. */
  #fitting(): { cols: number; rows: number } | undefined {
    const cell = this.#term?.renderer?.getMetrics();
    if (cell === undefined || !(cell.width > 0 && cell.height > 0)) return undefined;
    const { clientWidth, clientHeight } = this.container;
    const css = getComputedStyle(this.container);
    const held = (length: number, start: string, end: string, size: number) => Math.floor((length - (Number.parseInt(start) || 0) - (Number.parseInt(end) || 0)) / size);
    return {
      cols: Math.max(MIN_COLS, held(clientWidth - SCROLLBAR_PX, css.paddingLeft, css.paddingRight, cell.width)),
      rows: Math.max(1, held(clientHeight, css.paddingTop, css.paddingBottom, cell.height)),
    };
  }

  /** @internal The controller asks the gateway for the size its window fits; viewers keep the
   * gateway's. */
  proposeSize(): void {
    const s = this.state;
    if (s?.status !== 'open' || s.role !== 'controller') return;
    // A hidden container (a background tab) measures 0 × 0: its size is the last one.
    if (!this.visible || this.unmeasurable()) return;
    const size = this.#fitting();
    if (size === undefined) return;
    if (this.#requested !== null && this.#requested.cols === size.cols && this.#requested.rows === size.rows) return;
    this.#requested = { cols: size.cols, rows: size.rows };
    this.link?.post({ type: 'resize', cols: size.cols, rows: size.rows });
  }

  // --- An own link's messages (an embedder's session).

  /** @internal */
  protected override message(m: FromWorker): void {
    switch (m.type) {
      case 'diff':
        // The acks the worker held go first: each is of the screen before this diff.
        this.#heldAcks(m.acks);
        this.diff(m.diff);
        break;
      case 'echoAcks':
        this.#heldAcks(m.acks);
        break;
      case 'modes':
        this.setModes(m.modes);
        break;
      case 'clipboard':
        void this.clipboard(m.text);
        break;
      case 'rtt':
        this.rtt(m.srtt_ms);
        break;
    }
  }

  /** @internal */
  protected override netChanged(net: NetState): void {
    this.netState(net);
  }

  /** @internal */
  protected override sessionChanged(state: SessionState, prev: SessionState | null): void {
    if (this.wrongKind(state, false)) return;
    const wasOpen = prev?.status === 'open';
    this.role(state);
    this.attached(state);
    if (state.status === 'open' && !wasOpen) this.opened();
    // A watched job's new lease holder fits it to their box, whatever size it was given meanwhile.
    else if (state.status === 'open' && state.role === 'controller' && prev?.role !== 'controller' && this.#watching()) {
      this.#requested = null;
      this.proposeSize();
    }
  }

  /**
   * Screen-reader mode: a visually hidden mirror of the rows and a live region
   * that announces new output, inside the container. Default false. Live. Salsa's page's toggle
   * drives its own.
   */
  get screenReader(): boolean {
    return this.#reader?.on ?? false;
  }

  set screenReader(on: boolean) {
    const want = Boolean(on);
    if (this.#reader === null) {
      if (!want || this.driven) return;
      // In the box's corner: below the terminal, they would add to the size of a box that scrolls.
      const hide = (el: HTMLElement): HTMLElement => {
        Object.assign(el.style, {
          position: 'absolute',
          left: '0px',
          top: '0px',
          width: '1px',
          height: '1px',
          overflow: 'hidden',
          clipPath: 'inset(50%)',
          whiteSpace: 'nowrap',
        });
        return el;
      };
      const live = hide(document.createElement('div'));
      live.dataset['testid'] = 'sr-live';
      live.setAttribute('role', 'log');
      live.setAttribute('aria-live', 'polite');
      live.setAttribute('aria-relevant', 'additions');
      const rows = hide(document.createElement('div'));
      rows.dataset['testid'] = 'sr-rows';
      rows.setAttribute('role', 'list');
      rows.setAttribute('aria-label', 'Terminal rows');
      this.#readerDom = [live, rows];
      this.container.append(live, rows);
      this.#reader = new ScreenReader(live, rows, () => this.#readerSource(), () => this.canvas());
    }
    this.#reader.on = want;
  }

  /** @internal */
  protected override visibilityChanged(visible: boolean): void {
    if (visible) this.proposeSize();
    this.#shown();
    this.link?.wake();
  }

  /** Tells the gateway whether a person can see the terminal (`Visibility`): the document is
   * visible and the host shows the container. It is what proves that someone watches an agent's
   * tty job (require_observer). */
  #shown(): void {
    this.link?.post({ type: 'visibility', state: document.visibilityState === 'hidden' || !this.visible ? 'hidden' : 'visible' });
  }

  /** @internal */
  protected override disposeScreen(): void {
    clearTimeout(this.#resizeTimer);
    clearTimeout(this.#expiryTimer);
    this.#expiryTimer = undefined;
    clearTimeout(this.#echoTimer);
    this.#echoTimer = undefined;
    this.#echoHeld = undefined;
    this.#term?.dispose();
    this.#term = null;
    this.#draw = null;
    this.#oneRead = (work) => work();
    this.#steady = null;
    this.container.replaceChildren();
  }

  // --- The terminal's insides.

  /** A watch of an agent's session: it has had a `Lease` message. */
  #watching(): boolean {
    return this.state?.lease !== undefined;
  }

  /** Whether input is numbered and typeahead runs: while this page controls the session, as the
   * lease holder of a watched tty job too, whose watch session acknowledges its input (watching in
   * depth). */
  #numbering(): boolean {
    return this.controlling();
  }

  /** The emulator's screen for screen-reader mode: lines are numbered by lines scrolled so far. */
  #readerSource(): ReaderSource | null {
    const t = this.#term;
    const wasm = t?.wasmTerm;
    if (t === null || wasm === undefined) return null;
    const scrolled = this.#view.scrolled;
    return {
      scrolled,
      alt: wasm.isAlternateScreen(),
      rows: visibleLines(wasm, t.cols, t.rows),
      scrollbackLine: (n) => {
        const offset = wasm.getScrollbackLength() - (scrolled - n);
        return offset < 0 ? null : scrollbackLine(wasm, offset);
      },
    };
  }

  /** Sends a key; a press or repeat from the controller gets the next input number, returned. A
   * release goes only while the program asked for releases (`Modes.releases`): otherwise it
   * would make no bytes, and it is about half of typing's upstream. */
  #sendKey(key: KeyInput): number | undefined {
    if (this.state?.status !== 'open') return undefined;
    const press = key.action !== KeyAction.release;
    if (!press && !this.#modes.releases) return undefined;
    const numbered = press && this.#numbering() && this.#typeahead.numbers() ? { ...key, seq: ++this.#inputSeq } : key;
    if (press && numbered.seq === undefined) this.#typeahead.unnumbered();
    this.link?.post({ type: 'key', key: numbered });
    return numbered.seq;
  }

  #paste(text: string): void {
    if (text === '' || this.state?.status !== 'open') return;
    const seq = this.#numbering() && this.#typeahead.numbers() ? ++this.#inputSeq : undefined;
    this.link?.post({ type: 'paste', text, ...(seq === undefined ? {} : { seq }) });
    this.#typeahead.paste(seq);
  }

  /** Draws the shown predictions on the overlay (or clears it). */
  #drawOverlay(): void {
    const typeahead = this.#typeahead;
    const shown = typeahead.shown();
    // An echo the overlay was left to show is drawn in the frame that shows the overlay without it.
    if (this.#echoHeld !== undefined) {
      this.#echoHeld = undefined;
      this.link?.wake();
    }
    // Nothing to draw or to clear (most diffs): skip the layout reads.
    if (shown.length === 0 && !this.#overlay.drawn) return;
    const t = this.#term;
    const c = this.canvas();
    const wasm = t?.wasmTerm;
    const renderer = t?.renderer;
    if (t === null || c === null || wasm === undefined || renderer === undefined) return;
    const m = renderer.getMetrics();
    const r = renderer as unknown as { fontSize: number; fontFamily: string };
    const screen = viewportCells(wasm);
    const colors = this.#colors;
    const cells = shown.map((p) => {
      const cell = p.col >= 0 && p.col < t.cols && p.row >= 0 && p.row < t.rows ? screen[p.row * t.cols + p.col] : undefined;
      const fg = cell === undefined ? colors[0] : shownFg(this.#recolor.cell(cell));
      const bg = cell === undefined ? colors[1] : shownBg(this.#recolor.cell(cell));
      return { col: p.col, row: p.row, text: p.text, fg: css(fg), bg: css(bg) };
    });
    const newest = shown.at(-1);
    const cursor = newest === undefined ? null : { ...newest.cursor, color: css(colors[2]) };
    this.#overlay.draw(c, { ...m, font: `${r.fontSize}px ${r.fontFamily}` }, cells, typeahead.underline, cursor);
    typeahead.markDrawn();
  }

  /** The animation frames that began after `from` and by `to`. */
  #framesBetween(from: number, to: number): number {
    return this.#frameStarts.filter((f) => f > from && f <= to).length;
  }

  /** A key this session sent as `seq`: predicts it, and draws the prediction before returning. */
  #predictKey(e: KeyboardEvent, seq: number): void {
    this.#echoWatch.reset();
    // One read of the screen for the prediction and its drawing.
    this.#oneRead(() => this.#predict(e, seq));
  }

  #predict(e: KeyboardEvent, seq: number): void {
    const t = this.#term;
    const screen = t === null ? null : screenView(t);
    if (screen === null) return;
    const p = this.#typeahead.key(
      { key: e.key, ctrl: e.ctrlKey, alt: e.altKey, meta: e.metaKey, release: false },
      seq,
      screen,
      performance.now(),
    );
    if (p === null) return;
    this.#expireLater();
    const key: T3Key = { seq, key_ms: e.timeStamp };
    this.#t3Keys.push(key);
    if (this.#t3Keys.length > T3_KEYS) this.#t3Keys.shift();
    this.#drawOverlay();
    if (this.#typeahead.isShown(p)) {
      key.shown_ms = performance.now();
      key.frames = this.#framesBetween(key.key_ms, key.shown_ms);
      this.#awaitingFrame.push(key);
      // The frame that shows the prediction, which T3 times.
      this.link?.wake();
    }
  }

  /** A key this session sent without a number, as the controller: T3 times its echo all the same. */
  #watchEcho(e: KeyboardEvent): void {
    const t = this.#term;
    const screen = t === null ? null : screenView(t);
    if (screen === null || this.state?.status !== 'open' || !this.#numbering()) return;
    const key: T3Key = { key_ms: e.timeStamp };
    if (!this.#echoWatch.key({ key: e.key, ctrl: e.ctrlKey, alt: e.altKey, meta: e.metaKey }, screen, key)) return;
    this.#t3Keys.push(key);
    if (this.#t3Keys.length > T3_KEYS) this.#t3Keys.shift();
  }

  /** Each animation frame the link runs, after the worker's messages: the terminal's drawing,
   * T3's frame times, the paints, `ready`, and expiring predictions. */
  #onFrame(now: number): void {
    const frameStarts = this.#frameStarts;
    frameStarts.push(now);
    if (frameStarts.length > 120) frameStarts.shift();
    // An echo the overlay was left to show: this frame draws the terminal with it, and the
    // overlay without.
    if (this.#echoHeld !== undefined) {
      this.#echoHeld = undefined;
      this.#drawOverlay();
    }
    // The drawing, and whether it drew anything: one read of the screen for both.
    const nonBlank = this.#oneRead(() => {
      const t = this.#term;
      if (this.#repaintDue && t !== null) {
        this.#repaintDue = false;
        repaint(t);
      } else {
        this.#draw?.();
      }
      if (!this.#diffUnpainted) return null;
      this.#diffUnpainted = false;
      const wasm = t?.wasmTerm;
      return t !== null && wasm !== undefined && hasNonBlankCell(viewportCells(wasm), t.cols * t.rows);
    });
    if (nonBlank !== null) {
      this.#paints.push({ at: performance.timeOrigin + now, non_blank: nonBlank });
      if (this.#paints.length > TERMINAL_PAINTS) this.#paints.shift();
      if (nonBlank) this.firstPicture();
    }
    for (const k of this.#awaitingFrame) {
      if (k.shown_ms !== undefined && k.frame_ms === undefined) k.frame_ms = now;
      if (k.echo_ms !== undefined && k.echo_frame_ms === undefined) k.echo_frame_ms = now;
    }
    this.#awaitingFrame.length = 0;
    const typeahead = this.#typeahead;
    const outstanding = typeahead.predictions.length;
    if (outstanding > 0) {
      typeahead.expire(now);
      if (typeahead.predictions.length !== outstanding) this.#drawOverlay();
      this.#expireLater();
    }
  }

  /** An echo was written that the overlay shows already: the terminal and the overlay are drawn
   * for it in the next frame anything asks for (the next key's prediction, while a person
   * types), or in one asked for here once it has waited `ECHO_HELD_MS` (and under twice that:
   * one timer at a time). */
  #holdEcho(now: number): void {
    this.#echoHeld = now;
    this.#echoTimer ??= setTimeout(() => {
      this.#echoTimer = undefined;
      const since = this.#echoHeld;
      if (since === undefined) return;
      if (performance.now() - since >= ECHO_HELD_MS - 1) this.link?.wake();
      else this.#holdEcho(since);
    }, ECHO_HELD_MS);
  }

  /** Asks for a frame in a while, if a prediction is outstanding then: the frame expires it, or
   * asks again. One timer at a time. */
  #expireLater(): void {
    this.#expiryTimer ??= setTimeout(() => {
      this.#expiryTimer = undefined;
      if (this.#typeahead.predictions.length > 0) this.link?.wake();
    }, EXPIRY_LOOK_MS);
  }

  #onWindow<K extends keyof WindowEventMap>(type: K, listener: (e: WindowEventMap[K]) => void, options: boolean): void {
    window.addEventListener(type, listener, options);
    this.onDispose(() => window.removeEventListener(type, listener, options));
  }

  /** A click at `e` on a marker line: the `gap` event. */
  #gapClicked(e: MouseEvent): void {
    const t = this.#term;
    const recording = this.status.recording;
    if (t === null || t.hasSelection() || this.capturing(e) || recording === null) return;
    const buffer = terminalBuffer(t);
    const c = this.canvas();
    const height = t.renderer?.getMetrics().height;
    if (buffer === null || c === null || height === undefined) return;
    const row = Math.floor((e.clientY - c.getBoundingClientRect().top) / height);
    if (row < 0 || row >= t.rows) return;
    const line = buffer.length - t.rows - Math.floor(t.getViewportY()) + row;
    const gap = gapAt(buffer, this.#gaps, line);
    if (gap === undefined) return;
    const count = gap?.count ?? markerCount(buffer.line(line)) ?? 0;
    this.emit('gap', { recording, first: gap?.first ?? null, count });
  }

  /** A terminal wider than its box (one that isn't the controller's keeps the controller's size,
   * and its box scrolls): a sideways wheel, or Shift with the wheel, scrolls the box, and is the
   * box's (true). Any other wheel is ghostty-web's, for its scrollback. */
  #scrollSideways(e: WheelEvent): boolean {
    const box = this.container;
    if (box.scrollWidth <= box.clientWidth) return false;
    const across = e.deltaX !== 0 ? e.deltaX : e.shiftKey ? e.deltaY : 0;
    if (across === 0 || (!e.shiftKey && Math.abs(e.deltaX) < Math.abs(e.deltaY))) return false;
    const cell = this.#term?.renderer?.getMetrics().width ?? 9;
    box.scrollLeft += across * (e.deltaMode === 1 ? cell : e.deltaMode === 2 ? box.clientWidth : 1);
    return true;
  }

  #onTerminal(e: Event): boolean {
    const c = this.canvas();
    return c !== null && e.target instanceof Node && c.contains(e.target);
  }

  /** A mouse position in device pixels from the text area's top-left. */
  #devicePosition(e: MouseEvent): { x: number; y: number } {
    const r = this.canvas()?.getBoundingClientRect();
    const dpr = window.devicePixelRatio || 1;
    return {
      x: Math.max(0, Math.floor((e.clientX - (r?.left ?? 0)) * dpr)),
      y: Math.max(0, Math.floor((e.clientY - (r?.top ?? 0)) * dpr)),
    };
  }

  #sendMouse(mouse: MouseInput): void {
    if (!this.controlling()) return;
    this.link?.post({ type: 'mouse', mouse });
    if (mouse.action === MouseAction.press) this.#typeahead.mouse();
  }

  #sendFocus(now: boolean): void {
    if (!this.controlling() || this.#focused === now) return;
    this.#focused = now;
    this.link?.post({ type: 'focus', focused: now });
  }

  /** The input listeners: keys and pastes, mouse and wheel, focus, and the container's size. */
  #listen(): void {
    const container = this.container;
    // Input, in the capture phase so it is seen before ghostty-web's own handlers.
    this.on(
      container,
      'keydown',
      (e) => {
        // The escape chord: the Enter isn't sent, the modifiers it holds are
        // released, and the `escape` event says so; unless it is prevented, the keyboard leaves the
        // terminal.
        if (isEscapeChord(e, this.chord)) {
          e.preventDefault();
          e.stopPropagation();
          this.releaseModifiers();
          this.escaped();
          return;
        }
        if (e.isComposing || e.keyCode === 229 || clipboardShortcut(e)) return;
        if (MODIFIER_KEYS.has(e.key)) this.#heldModifiers.set(e.code, e.key);
        const seq = this.#sendKey({ key: e.key, code: e.code, mods: mods(e), action: e.repeat ? KeyAction.repeat : KeyAction.press });
        if (seq !== undefined) this.#predictKey(e, seq);
        else this.#watchEcho(e);
        if ([...e.key].length === 1 && !e.ctrlKey && !e.altKey && !e.metaKey) this.#reader?.typed(e.key);
      },
      true,
    );
    this.on(
      container,
      'keyup',
      (e) => {
        if (e.isComposing || e.keyCode === 229) return;
        this.#heldModifiers.delete(e.code);
        this.#sendKey({ key: e.key, code: e.code, mods: mods(e), action: KeyAction.release });
      },
      true,
    );
    this.on(
      container,
      'compositionend',
      (e) => {
        if (e.data) this.#sendKey({ key: 'Process', code: '', mods: 0, text: e.data, action: KeyAction.press });
      },
      true,
    );
    this.on(
      container,
      'paste',
      (e) => {
        const text = e.clipboardData?.getData('text/plain') ?? '';
        e.preventDefault();
        this.#paste(text);
      },
      true,
    );
    // A press in the room around the text (the host's `--salsa-terminal-padding`) is one at the
    // nearest cell, as in a desktop terminal: a drag from the margin selects from there, and a
    // program that tracks the mouse gets it there. Each listener, ghostty-web's on the canvas too,
    // then takes it as a press on the text.
    this.on(
      container,
      'mousedown',
      (e) => {
        const c = this.canvas();
        if (e.target !== container || c === null) return;
        const r = c.getBoundingClientRect();
        if (r.width === 0 || r.height === 0) return;
        const x = Math.min(Math.max(e.clientX, r.left), r.right - 1);
        const y = Math.min(Math.max(e.clientY, r.top), r.bottom - 1);
        c.dispatchEvent(new MouseEvent('mousedown', { ...pressOf(e), clientX: x, clientY: y, screenX: e.screenX + x - e.clientX, screenY: e.screenY + y - e.clientY }));
      },
      true,
    );
    // A click on a skipped-lines marker: a primary-button click
    // that isn't a drag (3 px), with no selection, on a marker line, says `gap`. While the program
    // tracks the mouse its clicks are the program's, so a Shift-click does.
    let pressedAt: { x: number; y: number } | null = null;
    this.on(
      container,
      'mousedown',
      (e) => {
        pressedAt = e.button === 0 && this.#onTerminal(e) ? { x: e.clientX, y: e.clientY } : null;
      },
      true,
    );
    this.on(
      container,
      'click',
      (e) => {
        const down = pressedAt;
        pressedAt = null;
        if (down === null || e.button !== 0 || !this.#onTerminal(e)) return;
        if (Math.abs(e.clientX - down.x) > 3 || Math.abs(e.clientY - down.y) > 3) return;
        this.#gapClicked(e);
      },
      true,
    );
    // Mouse input, in the capture phase on the terminal's container, so it is seen before
    // ghostty-web's handlers, which then never see what the program gets.
    this.on(
      container,
      'mousedown',
      (e) => {
        if (!this.#onTerminal(e) || !this.capturing(e)) return;
        const button = BUTTONS[e.button];
        if (button === undefined) return;
        e.preventDefault();
        e.stopPropagation();
        if (this.#term !== null) focusTerminal(this.#term);
        this.#held.add(e.button);
        this.#sendMouse({ action: MouseAction.press, button, mods: mods(e), ...this.#devicePosition(e) });
      },
      true,
    );
    this.#onWindow(
      'mouseup',
      (e) => {
        if (!this.#held.delete(e.button)) return;
        e.preventDefault();
        e.stopPropagation();
        this.#sendMouse({ action: MouseAction.release, button: BUTTONS[e.button]!, mods: mods(e), ...this.#devicePosition(e) });
      },
      true,
    );
    this.#onWindow(
      'mousemove',
      (e) => {
        if (!this.controlling() || this.#modes.mouse < 3) return;
        // Level 3 reports motion while a button is down; level 4 always, over the terminal.
        const first = this.#held.values().next();
        if (first.done === true && (this.#modes.mouse < 4 || !this.#onTerminal(e) || e.shiftKey)) return;
        const button = first.done === true ? MouseButton.none : BUTTONS[first.value]!;
        const pending = this.#motion === null;
        this.#motion = { action: MouseAction.motion, button, mods: mods(e), ...this.#devicePosition(e) };
        if (pending) {
          requestAnimationFrame(() => {
            if (this.#motion !== null) this.#sendMouse(this.#motion);
            this.#motion = null;
          });
        }
      },
      true,
    );
    this.on(
      container,
      'contextmenu',
      (e) => {
        if (this.#onTerminal(e) && this.capturing(e)) {
          e.preventDefault();
          e.stopPropagation();
        }
      },
      true,
    );
    this.on(
      container,
      'wheel',
      (e) => {
        if (!this.#onTerminal(e) || !this.controlling() || e.shiftKey) return;
        const toProgram = this.#modes.mouse > 0;
        if (!toProgram && !this.#modes.alt_scroll) return;
        e.preventDefault();
        e.stopPropagation();
        const term = this.#term;
        // One notch, or one line, per cell height.
        const cellHeight = term?.renderer?.getMetrics().height ?? 18;
        const cellWidth = term?.renderer?.getMetrics().width ?? 9;
        const unit = (mode: number, size: number, page: number) => (mode === 1 ? size : mode === 2 ? page : 1);
        const wheel = this.#wheel;
        wheel.y += e.deltaY * unit(e.deltaMode, cellHeight, cellHeight * (term?.rows ?? 24));
        wheel.x += e.deltaX * unit(e.deltaMode, cellWidth, cellWidth * (term?.cols ?? 80));
        const position = this.#devicePosition(e);
        const held = mods(e);
        for (const [axis, size, back, forward] of [
          ['y', cellHeight, MouseButton.wheelUp, MouseButton.wheelDown],
          ['x', cellWidth, MouseButton.wheelLeft, MouseButton.wheelRight],
        ] as const) {
          while (Math.abs(wheel[axis]) >= size) {
            const sign = Math.sign(wheel[axis]);
            wheel[axis] -= sign * size;
            if (toProgram) {
              this.#sendMouse({ action: MouseAction.press, button: sign < 0 ? back : forward, mods: held, ...position });
            } else if (axis === 'y') {
              const key = sign < 0 ? 'ArrowUp' : 'ArrowDown';
              this.#sendKey({ key, code: key, mods: 0, action: KeyAction.press });
            }
          }
        }
      },
      { capture: true, passive: false },
    );
    // Focus reports, for a program that asks for them (the gateway encodes them only then).
    this.on(
      container,
      'focusin',
      (e) => {
        if (!(e.relatedTarget instanceof Node && container.contains(e.relatedTarget))) this.#sendFocus(true);
      },
      false,
    );
    this.on(
      container,
      'focusout',
      (e) => {
        if (!(e.relatedTarget instanceof Node && container.contains(e.relatedTarget))) this.#sendFocus(false);
      },
      false,
    );
    const resize = new ResizeObserver(() => {
      clearTimeout(this.#resizeTimer);
      this.#resizeTimer = setTimeout(() => {
        this.updateAppearance();
        this.proposeSize();
      }, RESIZE_DEBOUNCE_MS);
    });
    resize.observe(container);
    this.onDispose(() => resize.disconnect());
    // Zoom changes devicePixelRatio, and with it the cell size in device pixels.
    this.watchRatio(() => this.updateAppearance());
  }

  /** The theme's foreground, background and cursor colours. */
  #themeColors(): [number, number, number] {
    return [this.#theme[0]!, this.#theme[1]!, this.#theme[2]!];
  }

  /** Sets the renderer's default colours, and the container's background, from `Diff.colors` (or
   * a new theme's), and its palette from the theme: the emulator's own colours are drawn in
   * these. */
  #applyColors(t: Terminal, c: [number, number, number]): void {
    this.#colors = c;
    const renderer = t.renderer;
    if (renderer === undefined) return;
    this.#recolor.set(this.#built, [...c, ...this.#theme.slice(3)]);
    renderer.setTheme({ ...ghosttyTheme(this.#theme), foreground: css(c[0]), background: css(c[1]), cursor: css(c[2]) });
    this.container.style.background = css(c[1]);
    this.#repaint(t);
  }

  /** Every row is drawn again: in the next frame, where the session's frames draw the terminal
   * (they show nothing sooner), else now. */
  #repaint(t: Terminal): void {
    if (this.#draw === null || this.link === null) {
      repaint(t);
      return;
    }
    this.#repaintDue = true;
    this.link.wake();
  }

  /** A diff's new size. ghostty-web's `resize` ends by drawing every row, of a screen the
   * diff's own cells are still to be written to: where the session's frames draw the terminal,
   * that picture is never shown, and the frame draws every row instead. (A session's first diff
   * resized, repainted for its colours and was then drawn: three whole screens for one picture,
   * 14 ms each on the reference machine, on the page's thread, ahead of its first picture.) */
  #resize(t: Terminal, cols: number, rows: number): void {
    const renderer = t.renderer;
    if (this.#draw === null || this.link === null || renderer === undefined) {
      t.resize(cols, rows);
      return;
    }
    const own = Object.hasOwn(renderer, 'render');
    const render = renderer.render;
    renderer.render = () => {};
    try {
      t.resize(cols, rows);
    } finally {
      if (own) renderer.render = render;
      else delete (renderer as { render?: unknown }).render;
    }
    this.#repaint(t);
  }

  /** The emulator threw on a diff: replace it with a new one at the diff's size, on a new
   * instance, and have the worker resume from nothing, so the gateway sends a full diff.
   * Scrollback from before is lost. */
  async #recover(d: DiffUpdate, error: unknown): Promise<void> {
    console.warn('the terminal emulator failed on a diff; resyncing', error);
    this.#resyncs += 1;
    this.#awaitingFull = true;
    await this.create(d.cols, d.rows);
    this.link?.post({ type: 'resync' });
  }

  /** Applies a diff, then acks it: at once, unless it must wait for a new terminal. */
  #applyDiff(d: DiffUpdate): Promise<void> | undefined {
    if (this.#awaitingFull && !d.full) return undefined;
    this.#awaitingFull = false;
    const term = this.#term;
    if (term === null) return this.create(d.cols, d.rows).then((t) => this.#writeDiff(t, d));
    return this.#writeDiff(term, d);
  }

  #writeDiff(t: Terminal, d: DiffUpdate): Promise<void> | undefined {
    const view = this.#view;
    const resized = t.cols !== d.cols || t.rows !== d.rows;
    const newEpoch = d.epoch !== view.epoch || resized;
    const wasAlt = t.wasmTerm?.isAlternateScreen() ?? false;
    const still = d.still === true;
    // The echo of predictions the overlay shows changes no pixel: no frame is asked for it.
    const colors = this.#colors;
    const shown =
      !still && this.link !== null && !resized && !d.full && d.colors === undefined && d.gap === undefined && t.getViewportY() === 0 &&
      echoShown(d.data, this.#overlay.shown, { fg: css(colors[0]), bg: css(colors[1]) });
    const judged = this.#typeahead.stats.mispredicted + this.#typeahead.stats.dropped;
    // A new geometry epoch: resize, then the full diff repaints.
    if (resized) this.#resize(t, d.cols, d.rows);
    view.epoch = d.epoch;
    try {
      if (this.#failNextWrite) {
        this.#failNextWrite = false;
        throw new Error('failNextWrite');
      }
      // Output brings a view in the scrollback to the bottom; a diff that writes no cell (a new
      // theme's colours) leaves it where the reader is.
      const place = writesNoCell(d.data) ? t.getViewportY() : 0;
      // A diff the worker found to change nothing (net/still-ack.ts: an `echo_ack` alone) is
      // not written, and asks for no frame.
      if (!still) {
        t.write(d.data);
        if (place !== 0) t.scrollToLine(place);
        this.#diffUnpainted = true;
        this.#steady?.(CURSOR_STEADY_MS);
        if (!shown) this.link?.wake();
      }
    } catch (e) {
      return this.#recover(d, e);
    }
    if (d.colors !== undefined) this.#applyColors(t, d.colors);
    if (d.gap !== undefined) this.#gaps.push({ first: d.gap[0], count: d.gap[1] });
    // The restricted subset sends a line feed only to scroll a line into the scrollback.
    let lineFeeds = 0;
    for (let i = 0; i < d.data.length; i++) if (d.data[i] === 0x0a) lineFeeds += 1;
    view.scrolled += lineFeeds;
    // Held only if judging it took no prediction back: the overlay then shows what it did.
    const typeahead = this.#typeahead;
    let held = false;
    const hold = (): boolean =>
      (held =
        shown &&
        typeahead.stats.mispredicted + typeahead.stats.dropped === judged &&
        typeahead.shown().every((p) => this.#overlay.shown?.cells.some((c) => c.col === p.col && c.row === p.row && c.text === p.text)));
    // One read of the screen for the judging and the overlay's drawing.
    this.#oneRead(() => this.#judgePredictions(t, d, lineFeeds > 0, newEpoch, wasAlt, still, undefined, hold));
    // Not held after all: the frame the write didn't ask for.
    if (shown && !held) this.link?.wake();
    if (this.#watching()) this.#keepCursorInView(t);
    this.#reader?.changed();
    view.diffs += 1;
    view.bytes += d.data.length;
    view.lastSeq = d.seq;
    this.link?.post({ type: 'ack', seq: d.seq });
    if (newEpoch && (this.#size?.cols !== d.cols || this.#size?.rows !== d.rows)) {
      this.#size = { cols: d.cols, rows: d.rows };
      this.emit('resize', this.#size);
    }
    return undefined;
  }

  /** Tells typeahead about an applied diff, and whether it scrolled, then redraws the overlay. */
  #judgePredictions(t: Terminal, d: DiffUpdate, scrolled: boolean, newEpoch: boolean, wasAlt: boolean, still: boolean, at?: number, hold?: () => boolean): void {
    const screen = screenView(t);
    if (screen === null) return;
    // When the diff came: now, or for an ack the worker held, when the worker got it.
    const now = at ?? performance.now();
    const switched = (t.wasmTerm?.isAlternateScreen() ?? false) !== wasAlt;
    const echoed = this.#typeahead.diff({ echoAck: d.echo_ack, full: d.full, newEpoch, scrolled, switched }, screen, now);
    for (const key of this.#echoWatch.diff(screen, d.full || newEpoch || scrolled || switched)) {
      key.echo_ms = now;
      this.#awaitingFrame.push(key);
    }
    for (const seq of echoed) {
      const key = this.#t3Keys.findLast((k) => k.seq === seq);
      if (key !== undefined && key.echo_ms === undefined) {
        key.echo_ms = now;
        if (!this.#awaitingFrame.includes(key)) this.#awaitingFrame.push(key);
      }
    }
    const held = hold?.() === true;
    if (held) this.#holdEcho(now);
    else this.#drawOverlay();
    // No frame comes for what draws nothing: the frame that showed these keys' echo is past, so
    // T3 has them as shown when the ack came. (A prediction still to be shown has asked for its
    // own frame, which clears the list.) An echo the overlay shows was on the screen before it came.
    if (still || held) for (const k of this.#awaitingFrame) if (k.echo_ms !== undefined) k.echo_frame_ms ??= now;
  }

  /** A watcher's terminal box scrolls (it keeps the job's size): after a diff, the cursor's row
   * is scrolled into the box when it lies outside it, so the job's prompt stays in sight. */
  #keepCursorInView(t: Terminal): void {
    const c = this.canvas();
    const height = t.renderer?.getMetrics()?.height;
    const wasm = t.wasmTerm;
    const container = this.container;
    if (c === null || height === undefined || wasm === undefined) return;
    const top = c.offsetTop + wasm.getCursor().y * height;
    if (top < container.scrollTop) container.scrollTop = top;
    else if (top + height > container.scrollTop + container.clientHeight) {
      container.scrollTop = top + height - container.clientHeight;
    }
  }
}
