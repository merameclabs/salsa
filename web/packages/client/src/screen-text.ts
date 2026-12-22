// The text of the emulator's rows, read the way the gateway's snapshot reads its own: an empty
// cell is a space, the spacer half of a wide character is nothing, a cell shows its whole
// grapheme, and each row is right-trimmed. (ghostty-web's `translateToString` drops empty cells
// and keeps only a cell's first codepoint.) The test hook, screen-reader mode, typeahead and the fuzz harness share it.

import type { GhosttyCell, GhosttyTerminal } from 'ghostty-web';

/** One cell's text: its whole grapheme (`grapheme()` reads a multi-codepoint cell), or '' if empty. */
export function cellText(cell: GhosttyCell, grapheme: () => string): string {
  if (cell.grapheme_len > 0) return grapheme();
  return cell.codepoint === 0 ? '' : String.fromCodePoint(cell.codepoint);
}

/** One row's text from its cells; `grapheme(x)` reads a multi-codepoint cell. */
export function lineText(cells: ArrayLike<GhosttyCell>, from: number, cols: number, grapheme: (x: number) => string): string {
  let line = '';
  for (let x = 0; x < cols; x++) {
    const cell = cells[from + x];
    if (cell === undefined || cell.width === 0) continue;
    line += cellText(cell, () => grapheme(x)) || ' ';
  }
  return line.replace(/ +$/, '');
}

/**
 * The visible cells, row by row: one read of the viewport. ghostty-web reuses the array, so read
 * it before the next write or read. (`getLine` reads the whole viewport too, then copies a row.)
 */
export function viewportCells(wasm: GhosttyTerminal): GhosttyCell[] {
  wasm.update();
  return wasm.getViewport();
}

/** The visible rows, each right-trimmed: one read of the viewport. */
export function visibleLines(wasm: GhosttyTerminal, cols: number, rows: number): string[] {
  const cells = viewportCells(wasm);
  const lines: string[] = [];
  for (let y = 0; y < rows; y++) {
    lines.push(lineText(cells, y * cols, cols, (x) => wasm.getGraphemeString(y, x)));
  }
  return lines;
}

/** Scrollback line `offset` (0 the oldest), right-trimmed; null if there is none. */
export function scrollbackLine(wasm: GhosttyTerminal, offset: number): string | null {
  const cells = wasm.getScrollbackLine(offset);
  if (cells === null) return null;
  return lineText(cells, 0, cells.length, (x) => wasm.getScrollbackGraphemeString(offset, x));
}
