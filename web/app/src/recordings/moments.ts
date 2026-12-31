// Where each step of a run is in its sessions' recordings, with no DOM (run.tsx
// draws the steps beside the player; moments.test.ts holds it).

import type { Run, RunEvent } from '@salsa/api';

/** How long before a step its moment is shown: a recording's start is kept in whole seconds, and
 * what led to the step is seen too. */
export const LEAD_MS = 1000;

/** The recording that holds `event` of `run`: that of the session its target last opened before it
 * (its own, for a run over several targets), or of the run's first for what came before any; null
 * for a run that opened none, or one with no recording. */
export function recordingOf(run: Pick<Run, 'sessions'>, events: readonly RunEvent[], event: RunEvent): string | null {
  const target = event.detail['target'];
  let session = run.sessions[0];
  for (const e of events) {
    if (e.seq > event.seq) break;
    const opened = e.kind === 'session' ? run.sessions.find((s) => s.handle === e.detail['handle']) : undefined;
    if (opened !== undefined && (typeof target !== 'string' || opened.target === target)) session = opened;
  }
  return session?.recording || null;
}

/** Where in a recording that began at `started` (RFC 3339) the moment `at` (ms since the epoch) is,
 * in ms from its start. */
export function offsetOf(at: number, started: string): number {
  return Math.max(0, at - Date.parse(started) - LEAD_MS);
}

/** Where the player's position has its ticks, each a share of the recording's length (0 to 1): one
 * for each moment (a call's, a mark's, in ms), those that would stand on one another (within a
 * two-hundredth of the length) as one, in order. None while the length is 0. */
export function ticks(moments: readonly number[], duration: number): readonly number[] {
  if (!(duration > 0)) return [];
  const at = new Set<number>();
  for (const ms of moments) at.add(Math.round((Math.max(0, Math.min(duration, ms)) / duration) * 200) / 200);
  return [...at].sort((a, b) => a - b);
}
