// What `RecordingPlayer` and its two engines share: the states, the
// speeds, the timeline's entries, an engine's surface and what it tells its player.

import type { ErrorDetail } from '../session.ts';

import type { PlayerSpeed, PlayerState, TimelineEntry } from './types.ts';

export type { PlayerSpeed, PlayerState, RecordingKind, TimelineEntry } from './types.ts';

/** The speeds a player plays at. */
export const SPEEDS: readonly PlayerSpeed[] = [1, 2, 4, 8, 16];

/** An error a player shows, with its code. */
export class PlayerError extends Error {
  readonly code: string;
  constructor(code: string, message: string) {
    super(message);
    this.name = 'PlayerError';
    this.code = code;
  }
}

/** `e` as `{code, message}`: an error with a string `code` keeps it (an `ApiError` its `detail`),
 * anything else is `internal`. */
export function errorDetail(e: unknown): ErrorDetail {
  if (typeof e === 'object' && e !== null && typeof (e as { code?: unknown }).code === 'string') {
    const { code, detail, message } = e as { code: string; detail?: unknown; message?: unknown };
    const text = typeof detail === 'string' ? detail : typeof message === 'string' ? message : code;
    return { code, message: text };
  }
  return { code: 'internal', message: e instanceof Error ? e.message : String(e) };
}

/** What an engine tells its player. */
export interface EngineHost {
  /** The state now. */
  current(): PlayerState;
  state(state: PlayerState): void;
  /** The position moved (each frame while playing; the player paces its events). */
  time(): void;
  /** The engine failed: `error`. */
  fail(e: unknown): void;
  /** A desktop's timeline, once its summary has come. */
  timeline(entries: readonly TimelineEntry[], truncated: boolean): void;
}

/** One recording's playback, for its kind. */
export interface Engine {
  load(): Promise<void>;
  play(): void;
  pause(): void;
  seek(ms: number): void;
  speed: PlayerSpeed;
  readonly position: number;
  readonly duration: number;
  /** A desktop's frames drawn since `load()`; 0 for a terminal. */
  readonly presented: number;
  /** A terminal's visible lines; null for a desktop. */
  screenText(): string[] | null;
  dispose(): void;
}
