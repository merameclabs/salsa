// Blinking text (SGR 5). ghostty-web 0.4's renderer keeps the flag but draws the text steadily,
// so this hides blinking cells' text every other `BLINK_MS` (their background stays). It wraps
// two of the renderer's private methods: `renderCellText`, which draws one cell's text, and
// `render`, which the terminal calls at each animation frame it draws and which redraws only
// dirty rows unless forced. A phase change forces a full redraw, but only when blinking text was
// drawn. A terminal that is drawn only when a frame is asked for gives `due`: while blinking text
// shows, it is called at each phase's end.

import { type CanvasRenderer, CellFlags } from 'ghostty-web';

/** How long blinking text is shown, then hidden: Ghostty's cursor blink interval. */
export const BLINK_MS = 600;

interface RendererInternals {
  render(buffer: unknown, forceAll?: boolean, ...rest: unknown[]): void;
  renderCellText(cell: { flags: number }, col: number, row: number): void;
}

/** Makes `renderer` blink text that has the blink attribute; `due` asks for a frame (above). */
export function installTextBlink(renderer: CanvasRenderer, due?: () => void): void {
  const r = renderer as unknown as RendererInternals;
  const render = r.render.bind(r);
  const renderCellText = r.renderCellText.bind(r);
  /** Blinking text is in its hidden phase. */
  let hidden = false;
  /** Blinking text was drawn since the last phase change. */
  let drawn = false;
  /** The timer that asks for the next phase's frame. */
  let timer: ReturnType<typeof setTimeout> | undefined;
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
    if (due !== undefined && drawn && timer === undefined) {
      timer = setTimeout(() => {
        timer = undefined;
        due();
      }, BLINK_MS - (performance.now() % BLINK_MS) + 1);
    }
  };
}
