// What the page reaches of a desktop session's internals (internal to @salsa/client): the tap that
// Teach a skill watches the person's input by, and looks at the screen, made by the display worker:
// a taught step's (teach.tsx), and the picture an Ask sends with its question (ask.tsx).

import type { Tapped } from './demonstration.ts';

/** The most a picture for the model measures: a run's desktop image (the runner's `IMAGE`), so
 * that the model's coordinates are in a picture it sees whole. */
export const FIT = [1366, 768] as const;

/** A look: the screen as a PNG no larger than `fit` (`scale`, how much smaller, each way), the part
 * around `at` with a ring there, both base64, and whether the screen hid the `typed` characters
 * typed since the look before that typing (`goesOn`: more of it may come). */
export interface Look {
  readonly png: string;
  readonly scale: readonly [number, number];
  readonly part: string | null;
  readonly hid: boolean;
}

/** A part of a look's picture that shows what was typed in `field`, by the id of its first step. */
export interface Cover {
  readonly field: number;
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

export interface Watched {
  tap: ((input: Tapped) => void) | null;
  look(ask: { readonly fit: readonly [number, number]; readonly at?: readonly [number, number] | undefined; readonly typed?: number; readonly digit?: boolean; readonly goesOn?: boolean; readonly field?: number | undefined }): Promise<Look | null>;
  /** Where each of the looks with `typed` so far shows what was typed in `fields`, in their order;
   * null lets them go, and none (`[]`) begins a demonstration. */
  covers(fields: readonly number[] | null): Promise<readonly (readonly Cover[])[]>;
}

/** The desktop session of `element`, as watched, or null. */
export function watched(element: HTMLElement | null): Watched | null {
  const session = (element as (HTMLElement & { readonly session?: unknown }) | null)?.session;
  if (session === null || session === undefined || typeof (session as Watched).look !== 'function') return null;
  return session as Watched;
}
