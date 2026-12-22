// What the page reads of a desktop session's internals (internal to @salsa/client): the tap that
// Teach a skill watches the person's input by, and the canvas's pixels, made a PNG here: a taught
// step's screen (teach.tsx), and the picture an Ask sends with its question (ask.tsx).

import type { Tapped } from './demonstration.ts';

/** What the page reaches of a desktop session's internals: its tap and its canvas's pixels. */
export interface Watched {
  tap: ((input: Tapped) => void) | null;
  rgb(): Promise<{ readonly width: number; readonly height: number; readonly rgb: string } | null>;
}

/** The desktop session of `element`, as watched, or null. */
export function watched(element: HTMLElement | null): Watched | null {
  const session = (element as (HTMLElement & { readonly session?: unknown }) | null)?.session;
  if (session === null || session === undefined || typeof (session as Watched).rgb !== 'function') return null;
  return session as Watched;
}

/** What the canvas shows now, as base64 PNG, scaled down to fit `fit` (width, height) when it is
 * larger; null when it shows nothing. */
export async function screenOf(session: Watched, fit?: readonly [number, number]): Promise<string | null> {
  const shown = await session.rgb().catch(() => null);
  if (shown === null) return null;
  const { width, height } = shown;
  const canvas = document.createElement('canvas');
  canvas.width = width;
  canvas.height = height;
  const context = canvas.getContext('2d');
  if (context === null) return null;
  const rgb = atob(shown.rgb);
  const image = context.createImageData(width, height);
  const data = image.data;
  for (let i = 0, j = 0; i + 2 < rgb.length; i += 3, j += 4) {
    data[j] = rgb.charCodeAt(i);
    data[j + 1] = rgb.charCodeAt(i + 1);
    data[j + 2] = rgb.charCodeAt(i + 2);
    data[j + 3] = 255;
  }
  context.putImageData(image, 0, 0);
  let out = canvas;
  const scale = fit === undefined ? 1 : Math.min(1, fit[0] / width, fit[1] / height);
  if (scale < 1) {
    out = document.createElement('canvas');
    out.width = Math.max(1, Math.round(width * scale));
    out.height = Math.max(1, Math.round(height * scale));
    out.getContext('2d')?.drawImage(canvas, 0, 0, out.width, out.height);
  }
  return out.toDataURL('image/png').slice('data:image/png;base64,'.length);
}
