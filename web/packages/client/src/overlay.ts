// The typeahead overlay: a canvas over the terminal's, on the same device pixels, that draws the
// shown predictions: each cell's background, then its
// character in the renderer's font and the emulator cell's colours, an underline when asked,
// and a block cursor at the predicted cursor. It is redrawn synchronously, from the keydown
// handler that made a prediction and after each applied diff, so a prediction is in the first
// frame after its key.
//
// It covers the rows it draws on and no more (one row, for keys typed at a prompt), across the
// terminal's width, and takes no room before anything is shown. As large as the terminal, it was
// a second layer of the terminal's size for the browser to blend in every frame, drawn on or
// not: with a prediction shown for every key typed, a page's compositing cost four times a
// terminal's without it. Across the whole row, it is moved and sized only when the row changes:
// a canvas placed around each key's cell was a style and a layout for every key.

/** One prediction to draw, with its emulator cell's colours (CSS). */
export interface OverlayCell {
  col: number;
  row: number;
  text: string;
  fg: string;
  bg: string;
}

/** How the terminal's renderer draws a cell. */
export interface CellMetrics {
  width: number;
  height: number;
  baseline: number;
  font: string;
}

/** What the overlay shows. */
export interface OverlayPicture {
  cells: OverlayCell[];
  underline: boolean;
  cursor: { col: number; row: number } | null;
}

/** A diff that is one run of plain characters at a place, then the cursor's place: an echo. */
const ECHO = /^\x1b\[(\d*)(?:;(\d+))?H([\x20-\x7e]+)\x1b\[(\d*)(?:;(\d+))?H$/;

/**
 * Whether a diff's bytes change no pixel of a terminal under `shown`: it writes, in the default
 * colours (`plain`), only characters the overlay shows in those colours, not underlined, and
 * leaves the cursor in a cell the overlay covers. Such a diff is the echo of predictions that
 * are shown: the terminal needn't be drawn for it, nor the overlay again, until the next frame
 * that is drawn anyway. The gateway's encoder writes a changed run as its place, its
 * characters, and the cursor's place (`salsa-term`'s `encode.rs`), with colours only where they
 * aren't the default; anything else is not such a diff.
 */
export function echoShown(data: Uint8Array, shown: OverlayPicture | null, plain: { fg: string; bg: string }): boolean {
  if (shown === null || shown.underline || data.length > 64) return false;
  const m = ECHO.exec(String.fromCharCode(...data));
  if (m === null) return false;
  const at = (col: number, row: number): OverlayCell | undefined => shown.cells.find((c) => c.col === col && c.row === row);
  const row = Number(m[1] || 1) - 1;
  const col = Number(m[2] ?? 1) - 1;
  for (const [i, ch] of [...m[3]!].entries()) {
    const cell = at(col + i, row);
    if (cell === undefined || (cell.text || ' ') !== ch || cell.fg !== plain.fg || cell.bg !== plain.bg) return false;
  }
  const y = Number(m[4] || 1) - 1;
  const x = Number(m[5] ?? 1) - 1;
  return (shown.cursor?.col === x && shown.cursor.row === y) || at(x, y) !== undefined;
}

export class Overlay {
  readonly canvas: HTMLCanvasElement;
  #ctx: CanvasRenderingContext2D;
  /** Something is drawn. */
  #dirty = false;
  /** The font the context has. */
  #font = '';
  /** What is drawn, if anything. */
  shown: OverlayPicture | null = null;

  constructor() {
    this.canvas = document.createElement('canvas');
    this.canvas.dataset['testid'] = 'typeahead-overlay';
    this.canvas.setAttribute('aria-hidden', 'true');
    this.canvas.className = 'typeahead-overlay';
    // Until it first covers the terminal's canvas it takes no room: at a canvas's default 300 × 150,
    // below the terminal's, it made a box that scrolls (a viewer's, a watch's) scroll into blank.
    this.canvas.width = 0;
    this.canvas.height = 0;
    Object.assign(this.canvas.style, { left: '0px', top: '0px' });
    this.#ctx = this.canvas.getContext('2d')!;
  }

  /** Whether something is drawn. */
  get drawn(): boolean {
    return this.#dirty;
  }

  /** Draws `cells` (and the cursor at `cursor`, if any) over `under`. */
  draw(
    under: HTMLCanvasElement,
    m: CellMetrics,
    cells: OverlayCell[],
    underline: boolean,
    cursor: { col: number; row: number; color: string } | null,
  ): void {
    const c = this.canvas;
    this.shown = cells.length === 0 ? null : { cells, underline, cursor };
    if (cells.length === 0) {
      // Nothing shown: the few cells it covered are cleared. (Its size is kept: a canvas given a
      // new size for every key typed cost the page more than the layer it saved.)
      if (this.#dirty) this.#ctx.clearRect(0, 0, c.width, c.height);
      this.#dirty = false;
      return;
    }
    this.#dirty = true;
    const scale = under.width / Math.max(1, under.clientWidth || parseFloat(under.style.width) || under.width);
    // The rows drawn on, on the terminal canvas's own device pixels, so that a character falls
    // on the pixels it would with a canvas of the terminal's size.
    const rows = (cursor === null ? cells : [...cells, cursor]).map((a) => a.row);
    const y0 = Math.max(0, Math.floor(Math.min(...rows) * m.height * scale));
    const w = under.width;
    const h = Math.max(0, Math.min(under.height, Math.ceil((Math.max(...rows) + 1) * m.height * scale)) - y0);
    const ctx = this.#ctx;
    // A new size clears the canvas, and its context's state.
    if (c.width !== w || c.height !== h) {
      c.width = w;
      c.height = h;
      this.#font = '';
    } else {
      ctx.clearRect(0, 0, w, h);
    }
    const css = { width: `${w / scale}px`, height: `${h / scale}px`, left: `${under.offsetLeft}px`, top: `${under.offsetTop + y0 / scale}px` };
    for (const k of ['width', 'height', 'left', 'top'] as const) if (c.style[k] !== css[k]) c.style[k] = css[k];
    // The font is set when it is another, or the context is new: a canvas parses it each time.
    if (this.#font !== m.font) {
      ctx.font = this.#font = m.font;
      ctx.textBaseline = 'alphabetic';
    }
    ctx.save();
    ctx.translate(0, -y0);
    ctx.scale(scale, scale);
    for (const c of cells) {
      const x = c.col * m.width;
      const y = c.row * m.height;
      ctx.fillStyle = c.bg;
      ctx.fillRect(x, y, m.width, m.height);
      if (c.text !== '') {
        ctx.fillStyle = c.fg;
        ctx.fillText(c.text, x, y + m.baseline);
      }
      if (underline) {
        ctx.fillStyle = c.fg;
        ctx.fillRect(x, y + m.height - 2, m.width, 1);
      }
    }
    if (cursor !== null) {
      ctx.fillStyle = cursor.color;
      ctx.fillRect(cursor.col * m.width, cursor.row * m.height, m.width, m.height);
    }
    ctx.restore();
  }
}
