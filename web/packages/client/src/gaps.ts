// The skipped lines' markers, without the DOM: the gateway skips
// the lines a congested viewer can't take, and the terminal shows a faint `--- N lines skipped ---`
// (or `--- 1 line skipped ---`) in their place. A diff's `gap: [first, count]` names them: the
// session's lines `[first, first + count)`. The k-th marker from the bottom of the buffer stands
// for the k-th newest gap the session received, when their counts agree.

/** A gap in the session's output: the session's lines `[first, first + count)` were skipped. */
export interface TerminalGap {
  readonly first: number;
  readonly count: number;
}

/** A terminal's buffer: the scrollback's lines, oldest first, then the screen's rows. */
export interface BufferLines {
  readonly length: number;
  /** Line `i`'s text, right-trimmed. */
  line(i: number): string;
}

/** N, if `text` is exactly a gap marker: `--- N lines skipped ---`, or `--- 1 line skipped ---`. */
export function markerCount(text: string): number | null {
  const m = /^--- ([1-9][0-9]*) (lines?) skipped ---$/.exec(text);
  if (m === null) return null;
  const n = Number(m[1]);
  return (n === 1) === (m[2] === 'line') ? n : null;
}

/** The gap that marker line `i` stands for: the k-th marker from the bottom of the buffer stands
 * for the k-th newest gap, when their counts agree. `undefined` if `i` isn't a marker; `null` if
 * it matches no gap the session received. */
export function gapAt(buffer: BufferLines, gaps: readonly TerminalGap[], i: number): TerminalGap | null | undefined {
  const count = markerCount(buffer.line(i));
  if (count === null) return undefined;
  let newer = 0;
  for (let j = i + 1; j < buffer.length; j++) if (markerCount(buffer.line(j)) !== null) newer++;
  const gap = gaps[gaps.length - 1 - newer];
  return gap !== undefined && gap.count === count ? gap : null;
}

/** The buffer line of the k-th newest marker (0 the newest), or null. */
export function markerLine(buffer: BufferLines, k: number): number | null {
  let seen = 0;
  for (let i = buffer.length - 1; i >= 0; i--) {
    if (markerCount(buffer.line(i)) === null) continue;
    if (seen === k) return i;
    seen++;
  }
  return null;
}
