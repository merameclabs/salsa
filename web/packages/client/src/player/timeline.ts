// The desktop player's timeline: an agent's calls and the recording's marks,
// from the records summary, as rows of text.

import { clock } from './asciicast.ts';
import type { TimelineEntry } from './types.ts';

/** A row's text: `M:SS · #N TOOL · STATUS` for a call (`…` while its reply hasn't come), and
 * `M:SS · TEXT` for a mark. */
export function rowText(entry: TimelineEntry): string {
  const at = clock(entry.tMs);
  if (entry.kind === 'call') return `${at} · #${entry.call ?? 0} ${entry.tool ?? ''} · ${entry.status ?? '…'}`;
  return `${at} · ${entry.text ?? ''}`;
}

/** The last row of a summary whose timeline stopped at 10,000 items. */
export const MORE = '… more not listed';

/** The index of the newest row at or before `position_ms`, or -1. */
export function currentRow(entries: readonly TimelineEntry[], position_ms: number): number {
  let current = -1;
  for (let i = 0; i < entries.length; i++) {
    if (entries[i]!.tMs > position_ms) break;
    current = i;
  }
  return current;
}
