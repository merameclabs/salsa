// The browser's emulator: how every ghostty-web terminal is set up, shared by
// the page and the differential fuzz harness in Node, so it imports nothing from Vite.
//
// ghostty-web 0.4.0's WASM terminal has quirks the gateway's engine doesn't share:
// - one WASM instance can't serve many terminals (memory faults after a few thousand), so each
//   emulator gets its own instance of one compiled module;
// - a colour of 0 in its config means "Ghostty's default", so the theme's black would become
//   Ghostty's 0x1d1f21: every colour goes in as 0x1000000 | rgb, which is exact;
// - its renderer skips black cell backgrounds (0, 0, 0), letting the row's theme background
//   show: `installBlackBackground` fills them;
// - mode 2027 (grapheme clustering) starts on, and the gateway keeps it off;
// - `open()` registers OSC 8 and URL link providers, and a Ctrl- or Meta-click opens a link:
//   `disableLinks` removes them, for the recordings player, which opens nothing;
// - its scrollback limit is in bytes, not lines, and pruned a page at a time: `scrollbackBytes`;
// - a drag near its top or bottom edge selects to the edge row's end with nothing to scroll:
//   `installEdgeSelection`;
// - its cells' colours are resolved through its config's theme, which can't change once it is
//   made (it ignores OSC 4/10/11): `Recolor` draws them in a new theme.
// `buildWasmConfig`, `renderCellBackground`, `renderCellText`, `linkDetector`, `scrollbarOpacity` and
// the selection's `updateAutoScroll` are private, pinned to 0.4.0; a rename throws.

import { CellFlags, Ghostty, type CanvasRenderer, type GhosttyCell, type GhosttyTerminal, type Terminal } from 'ghostty-web';

/** The bytes every new emulator is written first: grapheme clustering (mode 2027) off. */
export const EMULATOR_INIT = '\x1b[?2027l';

/** ghostty-web's terminal config, with every colour exact. */
export interface WasmConfig {
  scrollbackLimit: number;
  fgColor: number;
  bgColor: number;
  cursorColor: number;
  palette: number[];
}

/** An exact colour: the 0x1000000 bit keeps black from meaning "the default". */
function exact(rgb: number): number {
  return 0x1000000 | rgb;
}

/** The lines of scrollback each terminal keeps. */
export const SCROLLBACK_LINES = 10_000;

/** Ghostty's bytes for `lines` lines of `cols` cells. A page holds the same number of cells at
 * any width, about 13.5 bytes each with the page's other tables; 16 covers that and the page
 * being filled. The limit is a cap: pages are allocated as lines arrive. Read as lines, 10,000
 * bytes kept 418 lines at 215 columns, and gap markers scrolled away. */
export function scrollbackBytes(lines: number, cols: number): number {
  return lines * Math.max(cols, 1) * 16;
}

/** The config for `theme` (foreground, background, cursor, then palette 0–15, each 0xRRGGBB),
 * with `scrollback` bytes of scrollback. */
export function wasmConfig(theme: readonly number[], scrollback: number): WasmConfig {
  return {
    scrollbackLimit: scrollback,
    fgColor: exact(theme[0]!),
    bgColor: exact(theme[1]!),
    cursorColor: exact(theme[2]!),
    palette: theme.slice(3, 19).map(exact),
  };
}

/**
 * A `Ghostty` on a new instance of `module`. The engine's log lines are dropped: ghostty-web's
 * own loader prints them, and its warnings about colour OSCs it can't apply would flood the
 * console. Instantiation is async: Chrome refuses large synchronous instantiation on the main
 * thread.
 */
export async function newGhostty(module: WebAssembly.Module): Promise<Ghostty> {
  const instance = await WebAssembly.instantiate(module, { env: { log: () => {} } });
  return new Ghostty(instance);
}

/** Replaces the terminal's private `buildWasmConfig` (also called by `reset()`) with `config`. */
export function installWasmConfig(terminal: object, config: () => WasmConfig): void {
  const t = terminal as { buildWasmConfig?: unknown };
  if (typeof t.buildWasmConfig !== 'function') throw new Error('ghostty-web: Terminal.buildWasmConfig is gone');
  t.buildWasmConfig = config;
}

/**
 * Turns off an opened terminal's links: its link detector is disposed and removed, so hovering
 * finds no link and a click opens none (its handlers return early without a detector).
 */
export function disableLinks(terminal: object): void {
  const t = terminal as { linkDetector?: { dispose(): void } | undefined };
  if (t.linkDetector === undefined || typeof t.linkDetector.dispose !== 'function') {
    throw new Error('ghostty-web: Terminal.linkDetector is gone');
  }
  t.linkDetector.dispose();
  t.linkDetector = undefined;
}

interface RendererInternals {
  renderCellBackground(cell: GhosttyCell, col: number, row: number): void;
  isInSelection(col: number, row: number): boolean;
  ctx: CanvasRenderingContext2D;
  metrics: { width: number; height: number };
}

/**
 * Makes `renderer` fill black cell backgrounds, which it otherwise skips. A cell whose
 * background after inverse is (0, 0, 0) is filled black; selected cells keep ghostty-web's
 * selection colour.
 */
export function installBlackBackground(renderer: CanvasRenderer): void {
  const r = renderer as unknown as RendererInternals;
  if (typeof r.renderCellBackground !== 'function' || typeof r.isInSelection !== 'function') {
    throw new Error('ghostty-web: CanvasRenderer.renderCellBackground is gone');
  }
  const renderCellBackground = r.renderCellBackground.bind(r);
  r.renderCellBackground = (cell, col, row) => {
    if (shownBg(cell) !== 0 || r.isInSelection(col, row)) {
      renderCellBackground(cell, col, row);
      return;
    }
    const { width, height } = r.metrics;
    r.ctx.fillStyle = '#000000';
    r.ctx.fillRect(col * width, row * height, width * cell.width, height);
  };
}

/**
 * A terminal drawn in a theme other than the one its emulator was made with (a host's theme
 * change). ghostty-web 0.4.0's emulator gives each cell
 * its colours resolved through the theme of its config, and can't change that theme once made
 * (it has no call for it, and ignores OSC 4/10/11): so the renderer maps each colour of that
 * theme, as it draws a cell, to the same entry of the theme now. A cell given an RGB or 256-colour
 * colour that happens to be one of the first theme's is mapped too: a pixel's worth of
 * difference, against losing the scrollback to a new emulator.
 */
export class Recolor {
  #fg = new Map<number, number>();
  #bg = new Map<number, number>();

  /** Maps `built`'s colours (foreground, background, cursor, then palette 0–15, each 0xRRGGBB, as
   * `DEFAULT_THEME`) to `now`'s. A foreground is read as the default foreground first, then the
   * palette in order; a background as the default background first: a theme with one colour in
   * two places maps it as the cell most likely meant it. Nothing is mapped while the two are the
   * same. */
  set(built: readonly number[], now: readonly number[]): void {
    this.#fg = Recolor.#map(built, now, [0, ...PALETTE]);
    this.#bg = Recolor.#map(built, now, [1, ...PALETTE]);
  }

  static #map(built: readonly number[], now: readonly number[], order: readonly number[]): Map<number, number> {
    const map = new Map<number, number>();
    for (const i of order) if (!map.has(built[i]!)) map.set(built[i]!, now[i]!);
    for (const [from, to] of map) if (from === to) map.delete(from);
    return map;
  }

  /** Whether any colour is mapped. */
  get active(): boolean {
    return this.#fg.size > 0 || this.#bg.size > 0;
  }

  /** `cell` with its colours mapped: itself when none is. */
  cell(cell: GhosttyCell): GhosttyCell {
    if (!this.active) return cell;
    const fg = cellRgb(cell.fg_r, cell.fg_g, cell.fg_b);
    const bg = cellRgb(cell.bg_r, cell.bg_g, cell.bg_b);
    const f = this.#fg.get(fg);
    const b = this.#bg.get(bg);
    if (f === undefined && b === undefined) return cell;
    const out = { ...cell };
    if (f !== undefined) [out.fg_r, out.fg_g, out.fg_b] = [(f >> 16) & 0xff, (f >> 8) & 0xff, f & 0xff];
    if (b !== undefined) [out.bg_r, out.bg_g, out.bg_b] = [(b >> 16) & 0xff, (b >> 8) & 0xff, b & 0xff];
    return out;
  }
}

/** The palette's places in a theme's values. */
const PALETTE = Array.from({ length: 16 }, (_, i) => 3 + i);

/** What `installRecolor` reaches of ghostty-web's renderer. */
interface RecolorInternals {
  renderCellBackground(cell: GhosttyCell, col: number, row: number): void;
  renderCellText(cell: GhosttyCell, col: number, row: number): void;
}

/** Makes `renderer` draw each cell's colours through `recolor`. Installed after
 * `installBlackBackground`, which then sees the mapped colours. */
export function installRecolor(renderer: CanvasRenderer, recolor: Recolor): void {
  const r = renderer as unknown as RecolorInternals;
  if (typeof r.renderCellBackground !== 'function' || typeof r.renderCellText !== 'function') {
    throw new Error("ghostty-web: CanvasRenderer's renderCellBackground or renderCellText is gone");
  }
  const background = r.renderCellBackground.bind(r);
  const text = r.renderCellText.bind(r);
  r.renderCellBackground = (cell, col, row) => background(recolor.cell(cell), col, row);
  r.renderCellText = (cell, col, row) => text(recolor.cell(cell), col, row);
}

/**
 * Redraws every row of `terminal`, after its renderer's theme changed, with its scrollbar as it is
 * now (ghostty-web's private `scrollbarOpacity`): render's default, shown, paints the scrollbar's
 * strip over the right 14 px of every row, and only a row that changes repaints it, so a joined
 * viewer's last column and a half stayed blank.
 */
export function repaint(terminal: Terminal): void {
  const renderer = terminal.renderer;
  if (renderer === undefined || terminal.wasmTerm === undefined) return;
  const scrollbar = (terminal as unknown as { scrollbarOpacity?: number }).scrollbarOpacity ?? 0;
  renderer.render(terminal.wasmTerm, true, terminal.getViewportY(), terminal, scrollbar);
}

/** What `ownRenderLoop` reaches of ghostty-web's terminal. */
interface LoopInternals {
  animationFrameId?: number | undefined;
  isDisposed: boolean;
  isOpen: boolean;
  scrollbarOpacity: number;
}

/**
 * Takes an opened terminal's render loop over. ghostty-web renders in an animation-frame
 * callback that asks for the next one for as long as the terminal lives: sixty callbacks a
 * second, and a frame for the browser to begin each time, with nothing to draw in nearly all of
 * them. That loop is stopped, and the function returned does one turn of it: the session calls it
 * from the frames it asks for. `due` is called at each scroll, so that one is asked for. (The
 * loop's other work, firing the event of a cursor's move to another row, has no listener:
 * Salsa's builds write that event's name short, and ghostty-web itself never listens.)
 */
export function ownRenderLoop(terminal: Terminal, due: () => void): () => void {
  const t = terminal as unknown as LoopInternals;
  if (typeof t.animationFrameId !== 'number' || typeof t.scrollbarOpacity !== 'number' || typeof t.isOpen !== 'boolean') {
    throw new Error("ghostty-web: the terminal's render loop is gone");
  }
  cancelAnimationFrame(t.animationFrameId);
  t.animationFrameId = undefined;
  terminal.onScroll(due);
  return () => {
    const { renderer, wasmTerm } = terminal;
    if (t.isDisposed || !t.isOpen || renderer === undefined || wasmTerm === undefined) return;
    renderer.render(wasmTerm, false, terminal.getViewportY(), terminal, t.scrollbarOpacity);
  };
}

/** The emulator's methods that change its screen. */
const SCREEN_WRITERS = ['write', 'resize'] as const;

/**
 * One copy of `wasm`'s viewport for every read between two changes of its screen. ghostty-web's
 * `getViewport` copies every cell of the screen out of the WebAssembly memory and into its
 * objects at each call (about 0.2 ms for a screen of 140 × 45), and a key typed read it three
 * times with the same screen each time but once: at the key (is the cursor at the end of its
 * line?), at its echo, which is the one change, and in the frame that draws the echo. The copy
 * made at the first read after a change (after `update()`, which brings the emulator's render
 * state up to it) serves until the next `write` or `resize`, which are all that change a
 * screen. ghostty-web fills the same array at each real read and nothing else writes to it, so
 * a held copy is the screen.
 */
export function oneScreenCopy(wasm: Pick<GhosttyTerminal, 'getViewport' | 'update' | (typeof SCREEN_WRITERS)[number]>): void {
  const read = wasm.getViewport.bind(wasm);
  let cells: GhosttyCell[] | null = null;
  for (const name of SCREEN_WRITERS) {
    const change = wasm[name] as (...args: unknown[]) => void;
    if (typeof change !== 'function') throw new Error(`ghostty-web: GhosttyTerminal.${name} is gone`);
    (wasm as unknown as Record<string, unknown>)[name] = (...args: unknown[]): void => {
      cells = null;
      change.apply(wasm, args);
    };
  }
  wasm.getViewport = () => {
    if (cells === null) {
      wasm.update();
      cells = read();
    }
    return cells;
  };
}

/**
 * One read of `wasm`'s viewport for everything a frame's work reads of it. ghostty-web's
 * `getViewport` copies every cell of the screen out of the WebAssembly memory and into its
 * objects at each call, and its `getLine`, which the renderer calls for the cursor's row and for
 * each row that changed, calls it for the whole screen each time: a key's echo read the screen
 * three or four times over, and a screen that scrolled once for every row. Nothing writes to
 * the terminal while a frame's work runs, so every read within the returned function's `work`
 * after the first gets what the first read; outside it, each call reads, as before.
 */
export function oneViewportRead(wasm: Pick<GhosttyTerminal, 'getViewport'>): <T>(work: () => T) => T {
  const read = wasm.getViewport.bind(wasm);
  let held = false;
  let cells: GhosttyCell[] | null = null;
  wasm.getViewport = () => {
    if (!held) return read();
    cells ??= read();
    return cells;
  };
  return (work) => {
    // A frame's work within a frame's work shares the outer one's read.
    if (held) return work();
    held = true;
    try {
      return work();
    } finally {
      held = false;
      cells = null;
    }
  };
}

/** The gateway's diff that writes no cell: only what the encoder ends every diff with
 * (`salsa-term`'s `encode.rs`, `finish`), the cursor's place (`CSI H`, `CSI row H` in the first
 * column, else `CSI row;col H`), then its visibility and its shape, each only when the client
 * doesn't have it already. */
const CURSOR_ONLY = /^(?:\x1b\[(?:\d+(?:;\d+)?)?H(?:\x1b\[\?25[hl])?(?:\x1b\[\d+ q)?)?$/;

/**
 * Whether a diff's `data` writes no cell, as a change of the screen's colours alone does (a
 * host's new theme): ghostty-web's `write()` scrolls a view back in the scrollback to the bottom,
 * and such a diff should leave the reader's place.
 */
export function writesNoCell(data: Uint8Array): boolean {
  return data.length <= 32 && CURSOR_ONLY.test(String.fromCharCode(...data));
}

/** What `installShadowSelection` reaches of ghostty-web's selection. */
interface SelectionInternals {
  boundClickHandler: ((e: MouseEvent) => void) | null;
  mouseDownTarget: EventTarget | null;
}

/**
 * Keeps a drag's selection in a terminal inside a shadow root (the elements' own). ghostty-web
 * clears the selection at a click outside its canvas, which it tells from the click's and the
 * mousedown's targets at the document; there, an event inside a shadow root has the root's host as
 * its target, so the click that ends a drag cleared the selection the drag had just made. Its
 * click handler is replaced by one that knows the host (and the click's composed path) as the
 * canvas, and passes any other click on to it; ghostty-web's `dispose()` removes it. In the
 * light DOM it changes nothing.
 */
export function installShadowSelection(terminal: object): void {
  const t = terminal as { renderer?: { getCanvas(): HTMLCanvasElement }; selectionManager?: SelectionInternals };
  const canvas = t.renderer?.getCanvas();
  const root = canvas?.getRootNode();
  if (canvas === undefined || !(root instanceof ShadowRoot)) return;
  const s = t.selectionManager;
  const original = s?.boundClickHandler;
  if (s === undefined || typeof original !== 'function') throw new Error("ghostty-web: the selection's click handler is gone");
  document.removeEventListener('click', original);
  const handler = (e: MouseEvent) => {
    if (s.mouseDownTarget === root.host || e.composedPath().includes(canvas)) return;
    original(e);
  };
  s.boundClickHandler = handler;
  document.addEventListener('click', handler);
}

/** What `installEdgeSelection` reaches of ghostty-web's selection. */
interface AutoScrollInternals {
  updateAutoScroll(offsetY: number, height: number): void;
  stopAutoScroll(): void;
  autoScrollDirection: number;
}

/**
 * Keeps a drag near the terminal's top or bottom edge on the cells it is over. ghostty-web scrolls
 * while a drag's pointer is within 30 px of either edge of its canvas, and its timer moves the
 * selection's end to the start of the first shown row (the end of the last, at the bottom) at each
 * tick, whether or not anything scrolled: with nothing to scroll that way, a drag along the second
 * row that stopped for 50 ms selected the row above instead. Its `updateAutoScroll`, which the
 * canvas's `mousemove` calls, is wrapped: the scroll it starts is stopped at once when the
 * terminal has nothing further that way. A pointer past the canvas's edge starts the scroll by
 * another path, which is left alone: there, the edge row's end is where the selection should end.
 */
export function installEdgeSelection(terminal: object): void {
  const t = terminal as { selectionManager?: AutoScrollInternals; getViewportY(): number; getScrollbackLength(): number };
  const s = t.selectionManager;
  if (s === undefined || typeof s.updateAutoScroll !== 'function' || typeof s.stopAutoScroll !== 'function' || typeof s.autoScrollDirection !== 'number') {
    throw new Error("ghostty-web: the selection's auto-scroll is gone");
  }
  const update = s.updateAutoScroll.bind(s);
  s.updateAutoScroll = (offsetY, height) => {
    update(offsetY, height);
    // The viewport's offset is lines above the bottom: 0 there, the scrollback's length at the top.
    const up = s.autoScrollDirection < 0;
    const room = up ? t.getViewportY() < t.getScrollbackLength() : t.getViewportY() > 0;
    if (s.autoScrollDirection !== 0 && !room) s.stopAutoScroll();
  };
}

/** A cell's colour as 0xRRGGBB. */
export function cellRgb(r: number, g: number, b: number): number {
  return (r << 16) | (g << 8) | b;
}

/** The foreground a cell is drawn in (inverse applied), as 0xRRGGBB. */
export function shownFg(cell: GhosttyCell): number {
  return (cell.flags & CellFlags.INVERSE) !== 0 ? cellRgb(cell.bg_r, cell.bg_g, cell.bg_b) : cellRgb(cell.fg_r, cell.fg_g, cell.fg_b);
}

/** The background a cell is drawn in (inverse applied), as 0xRRGGBB. */
export function shownBg(cell: GhosttyCell): number {
  return (cell.flags & CellFlags.INVERSE) !== 0 ? cellRgb(cell.fg_r, cell.fg_g, cell.fg_b) : cellRgb(cell.bg_r, cell.bg_g, cell.bg_b);
}
