// The typeahead overlay: a canvas exactly over the terminal's, at the same
// device-pixel size, that draws the shown predictions: each cell's background, then its
// character in the renderer's font and the emulator cell's colours, an underline when asked,
// and a block cursor at the predicted cursor. It is redrawn synchronously, from the keydown
// handler that made a prediction and after each applied diff, so a prediction is in the first
// frame after its key.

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

export class Overlay {
  readonly canvas: HTMLCanvasElement;
  #ctx: CanvasRenderingContext2D;
  /** Something is drawn. */
  #dirty = false;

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

  /** Places the overlay exactly over `under`, at its device-pixel size. */
  #cover(under: HTMLCanvasElement): void {
    const c = this.canvas;
    if (c.width !== under.width || c.height !== under.height) {
      c.width = under.width;
      c.height = under.height;
    }
    if (c.style.width !== under.style.width) c.style.width = under.style.width;
    if (c.style.height !== under.style.height) c.style.height = under.style.height;
    const left = `${under.offsetLeft}px`;
    const top = `${under.offsetTop}px`;
    if (c.style.left !== left) c.style.left = left;
    if (c.style.top !== top) c.style.top = top;
  }

  /** Draws `cells` (and the cursor at `cursor`, if any) over `under`. */
  draw(
    under: HTMLCanvasElement,
    m: CellMetrics,
    cells: OverlayCell[],
    underline: boolean,
    cursor: { col: number; row: number; color: string } | null,
  ): void {
    this.#cover(under);
    const ctx = this.#ctx;
    if (this.#dirty) ctx.clearRect(0, 0, this.canvas.width, this.canvas.height);
    this.#dirty = cells.length > 0;
    if (cells.length === 0) return;
    const scale = under.width / Math.max(1, under.clientWidth || parseFloat(under.style.width) || under.width);
    ctx.save();
    ctx.scale(scale, scale);
    ctx.font = m.font;
    ctx.textBaseline = 'alphabetic';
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
