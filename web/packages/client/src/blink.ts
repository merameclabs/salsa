// Blinking text (SGR 5). ghostty-web 0.4's renderer keeps the flag but draws the text steadily,
// so this hides blinking cells' text every other `BLINK_MS` (their background stays). It wraps
// two of the renderer's private methods: `renderCellText`, which draws one cell's text, and
// `render`, which the terminal calls every animation frame and which redraws only dirty rows
// unless forced. A phase change forces a full redraw, but only when blinking text was drawn.

import { type CanvasRenderer, CellFlags } from 'ghostty-web';

/** How long blinking text is shown, then hidden: Ghostty's cursor blink interval. */
export const BLINK_MS = 600;

interface RendererInternals {
  render(buffer: unknown, forceAll?: boolean, ...rest: unknown[]): void;
  renderCellText(cell: { flags: number }, col: number, row: number): void;
}

/** Makes `renderer` blink text that has the blink attribute. */
export function installTextBlink(renderer: CanvasRenderer): void {
  const r = renderer as unknown as RendererInternals;
  const render = r.render.bind(r);
  const renderCellText = r.renderCellText.bind(r);
  /** Blinking text is in its hidden phase. */
  let hidden = false;
  /** Blinking text was drawn since the last phase change. */
  let drawn = false;
  r.renderCellText = (cell, col, row) => {
    if ((cell.flags & CellFlags.BLINK) !== 0) {
      drawn = true;
      if (hidden) return;
    }
    renderCellText(cell, col, row);
  };
  r.render = (buffer, forceAll, ...rest) => {
    const phase = Math.floor(performance.now() / BLINK_MS) % 2 === 1;
    if (phase !== hidden) {
      hidden = phase;
      forceAll = forceAll === true || drawn;
      drawn = false;
    }
    render(buffer, forceAll, ...rest);
  };
}
