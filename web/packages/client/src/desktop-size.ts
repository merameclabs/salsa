// The desktop an rdp open asks for: `Open.size` and
// `Open.scale`, from the desktop panel's box and the screen's device pixel ratio.
//
// - The box's whole size (its bounding rect: no border or padding, scroll bars included) in
//   device pixels, floored, so that a request never exceeds the box: a scroll bar would follow,
//   and feed the next request.
// - Capped at MAX_DESKTOP_AREA, V's own limit (3840 × 2160, design §8.5): a larger box asks for
//   that area at its aspect, and its picture is shown scaled.
// - Each side clamped to 200–8192 and the width rounded down to even, as SWP takes them.
// - `k` is desktop pixels per CSS pixel: the owner's canvas shows at `surface ÷ k` CSS px, one
//   device pixel a desktop pixel when the desktop is the size asked for. The scale (Windows'
//   `DesktopScaleFactor`) is `k` in percent, 100–500.

import { MAX_DESKTOP_SCALE, MAX_DESKTOP_SIDE, MIN_DESKTOP_SCALE, MIN_DESKTOP_SIDE } from './swp/index.ts';

/** The largest desktop the page asks for, in pixels: 3840 × 2160 (V's limit). */
export const MAX_DESKTOP_AREA = 3840 * 2160;

/** `Open.size` for `width` × `height` pixels: each side 200–8192, whole, the width even. */
export function desktopSize(width: number, height: number): [number, number] {
  const clamp = (n: number) => Math.min(MAX_DESKTOP_SIDE, Math.max(MIN_DESKTOP_SIDE, Math.floor(n) || 0));
  const w = clamp(width);
  return [w - (w % 2), clamp(height)];
}

/** What the page asks for. */
export interface DesktopRequest {
  width: number;
  height: number;
  /** `Open.scale`, `Resize.scale`: 100–500. */
  scale: number;
  /** Desktop pixels per CSS pixel. */
  k: number;
}

/** The request for a box of `cssW` × `cssH` CSS px at a device pixel ratio of `dpr`. */
export function desktopRequest(cssW: number, cssH: number, dpr: number): DesktopRequest {
  const ratio = Number.isFinite(dpr) && dpr > 0 ? dpr : 1;
  const W = Math.floor((Number.isFinite(cssW) ? Math.max(0, cssW) : 0) * ratio);
  const H = Math.floor((Number.isFinite(cssH) ? Math.max(0, cssH) : 0) * ratio);
  const f = W * H > MAX_DESKTOP_AREA ? Math.sqrt(MAX_DESKTOP_AREA / (W * H)) : 1;
  const [width, height] = desktopSize(Math.floor(W * f), Math.floor(H * f));
  const k = ratio * f;
  const scale = Math.min(MAX_DESKTOP_SCALE, Math.max(MIN_DESKTOP_SCALE, Math.round(100 * k)));
  return { width, height, scale, k };
}

/**
 * The factor a desktop shows at, desktop pixels per CSS pixel: `k`, its 100%
 * (the owner's display factor, 1 for any other), or, fitted to a `box` of CSS px, the larger
 * factor that shows the whole `surface` in it, its aspect kept. A surface that fits shows at `k`:
 * fitting never scales a desktop up. With no box (100%, or none measured yet) or no surface, `k`.
 */
export function shownFactor(k: number, box: readonly [number, number] | null, surface: readonly [number, number] | null): number {
  if (box === null || surface === null || !(box[0] > 0 && box[1] > 0)) return k;
  const fit = Math.max(surface[0] / box[0], surface[1] / box[1]);
  return Number.isFinite(fit) && fit > k ? fit : k;
}

/**
 * Where a shown desktop of `width` × `height` CSS px stands in its `box`: its left and top
 * margins, which put one that fits the box in the box's middle. One larger than the box on either
 * side (at 100%, scrolling) starts at the box's top left, as it does with no box. The margins are
 * whole device pixels at `ratio` (the page's device pixel ratio), so that a desktop pixel still
 * lands on a device pixel.
 */
export function middle(box: readonly [number, number] | null, width: number, height: number, ratio: number): [number, number] {
  // A fitted desktop is as wide (or as tall) as its box, give or take the division's rounding.
  const fits = box !== null && width <= box[0] + 0.01 && height <= box[1] + 0.01;
  if (!fits) return [0, 0];
  const r = ratio > 0 && Number.isFinite(ratio) ? ratio : 1;
  const half = (room: number) => Math.floor((Math.max(room, 0) / 2) * r) / r;
  return [half(box[0] - width), half(box[1] - height)];
}
