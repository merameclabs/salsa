// `RecordingPlayer`'s public types.

export type RecordingKind = 'terminal' | 'agent' | 'desktop';
export type PlayerState = 'idle' | 'loading' | 'ready' | 'playing' | 'paused' | 'seeking' | 'ended' | 'error';
export type PlayerSpeed = 1 | 2 | 4 | 8 | 16;

/** A desktop recording's timeline: an agent's call, or one of the recording's marks. */
export interface TimelineEntry {
  readonly tMs: number;
  readonly kind: 'call' | 'mark';
  /** A call's number. */
  readonly call: number | null;
  /** A call's tool. */
  readonly tool: string | null;
  /** A call's reply status; null while it had none. */
  readonly status: number | null;
  /** A mark's words. */
  readonly text: string | null;
}
