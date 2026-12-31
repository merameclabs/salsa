// A desktop's pointer (input-clipboard-files.md §2): surface positions, the
// buttons held, and the wheel, as SWP `Pointer`s.
//
// - Motion is coalesced: at most one `Pointer` per 4 ms, carrying the latest position; a timer
//   sends the last one.
// - A press or release goes at once with the new buttons and its position, replacing any motion
//   waiting. DOM's button bits 1, 4 and 2 (left, middle, right) are SWP's 1, 2 and 4.
// - The wheel's deltas accumulate per axis; every 50 px is one notch, sent at once. A line counts
//   19 px, and a page the canvas's CSS height (or width).
// - Pointer lock (SWP's `Pointer.dx` and `dy`): while the pointer is locked, motion's deltas sum
//   over the 4 ms it is coalesced, and every `Pointer` carries what wasn't sent yet, (0, 0) when
//   nothing; a press, release or wheel notch carries the motion it overtakes.
//
// The sender is pure: the view gives it positions, and its clock and timer.

import { invertingPixel } from './cursor.ts';
import type { PointerInput } from './net/protocol.ts';
import { MAX_POINTER_COORD, Wheel } from './swp/input.ts';

/** The most motion `Pointer`s: one per this many milliseconds. */
export const MOTION_INTERVAL_MS = 4;
/** Wheel pixels per notch. */
export const NOTCH_PX = 50;
/** Pixels per line of a line-mode wheel delta. */
export const LINE_PX = 19;

/** DOM `MouseEvent.buttons` as SWP's: left 1, middle 2, right 4. */
export function swpButtons(domButtons: number): number {
  return (domButtons & 1) | ((domButtons & 4) >> 1) | ((domButtons & 2) << 1);
}

/** The surface pixel under (clientX, clientY), for a canvas at `rect` showing a surface of
 * `width` × `height`, clamped to the surface. */
export function surfacePoint(
  clientX: number,
  clientY: number,
  rect: { left: number; top: number; width: number; height: number },
  width: number,
  height: number,
): { x: number; y: number } {
  const clamp = (v: number, max: number) => Math.min(Math.max(v, 0), max - 1);
  const x = rect.width > 0 ? Math.floor(((clientX - rect.left) * width) / rect.width) : 0;
  const y = rect.height > 0 ? Math.floor(((clientY - rect.top) * height) / rect.height) : 0;
  return { x: clamp(x, width), y: clamp(y, height) };
}

/** The clock and timer the sender uses. */
export interface Clock {
  now(): number;
  setTimeout(fn: () => void, ms: number): unknown;
  clearTimeout(handle: unknown): void;
}

/** The clock's timers alone, for what never asks the time. */
export type Timers = Pick<Clock, 'setTimeout' | 'clearTimeout'>;

export const realClock: Clock = {
  now: () => performance.now(),
  setTimeout: (fn, ms) => setTimeout(fn, ms),
  clearTimeout: (h) => clearTimeout(h as ReturnType<typeof setTimeout>),
};

export class PointerSender {
  readonly #send: (p: PointerInput) => void;
  readonly #clock: Clock;
  #buttons = 0;
  #at: { x: number; y: number } | null = null;
  /** When the last motion went out. */
  #lastMotion = -Infinity;
  /** Motion waiting for its turn, and the timer that sends it. */
  #pending: { x: number; y: number } | null = null;
  #timer: unknown = null;
  #wheel = { x: 0, y: 0 };
  /** Pointer lock: whether it is on, and the motion not yet sent, in desktop pixels. */
  #locked = false;
  #motion = { dx: 0, dy: 0 };

  constructor(send: (p: PointerInput) => void, clock: Clock = realClock) {
    this.#send = send;
    this.#clock = clock;
  }

  /** Pointer lock, on or off: while it is on, every `Pointer` carries relative motion. */
  lock(on: boolean): void {
    this.#locked = on;
    this.#motion = { dx: 0, dy: 0 };
  }

  /** Motion to (x, y): sent now, or within 4 ms with the latest position. Under pointer lock it
   * moved (dx, dy), whole desktop pixels, which are summed until it is sent. */
  move(x: number, y: number, dx = 0, dy = 0): void {
    this.#at = { x, y };
    if (this.#locked) {
      this.#motion.dx += dx;
      this.#motion.dy += dy;
    }
    const since = this.#clock.now() - this.#lastMotion;
    if (since >= MOTION_INTERVAL_MS && this.#timer === null) {
      this.#sendMotion(x, y);
      return;
    }
    this.#pending = { x, y };
    if (this.#timer === null) {
      this.#timer = this.#clock.setTimeout(() => {
        this.#timer = null;
        const p = this.#pending;
        this.#pending = null;
        if (p !== null) this.#sendMotion(p.x, p.y);
      }, Math.max(0, MOTION_INTERVAL_MS - since));
    }
  }

  #sendMotion(x: number, y: number): void {
    this.#lastMotion = this.#clock.now();
    this.#send({ x, y, buttons: this.#buttons, ...this.#relative() });
  }

  /** Under pointer lock, the motion not yet sent, as far as one `Pointer` carries it; nothing
   * otherwise. */
  #relative(): Pick<PointerInput, 'dx' | 'dy'> {
    if (!this.#locked) return {};
    const part = (d: number) => Math.max(-MAX_POINTER_COORD, Math.min(MAX_POINTER_COORD, d));
    const dx = part(this.#motion.dx);
    const dy = part(this.#motion.dy);
    this.#motion = { dx: this.#motion.dx - dx, dy: this.#motion.dy - dy };
    return { dx, dy };
  }

  #cancelMotion(): void {
    this.#pending = null;
    if (this.#timer !== null) {
      this.#clock.clearTimeout(this.#timer);
      this.#timer = null;
    }
  }

  /** A press or release: the buttons now held, at (x, y), sent at once. */
  buttonsAt(x: number, y: number, buttons: number): void {
    this.#cancelMotion();
    this.#at = { x, y };
    this.#buttons = buttons;
    this.#send({ x, y, buttons, ...this.#relative() });
  }

  /** A wheel event's deltas, in pixels, at (x, y): one `Pointer` per whole notch, at once. */
  wheel(x: number, y: number, dx: number, dy: number): void {
    this.#at = { x, y };
    this.#wheel.x += dx;
    this.#wheel.y += dy;
    const notches: number[] = [];
    for (; this.#wheel.y >= NOTCH_PX; this.#wheel.y -= NOTCH_PX) notches.push(Wheel.down);
    for (; this.#wheel.y <= -NOTCH_PX; this.#wheel.y += NOTCH_PX) notches.push(Wheel.up);
    for (; this.#wheel.x >= NOTCH_PX; this.#wheel.x -= NOTCH_PX) notches.push(Wheel.right);
    for (; this.#wheel.x <= -NOTCH_PX; this.#wheel.x += NOTCH_PX) notches.push(Wheel.left);
    if (notches.length > 0) this.#cancelMotion();
    for (const wheel of notches) this.#send({ x, y, buttons: this.#buttons, wheel, ...this.#relative() });
  }

  /** The page lost focus: if a button is held, a `Pointer` with none, at the last position. */
  releaseButtons(): void {
    if (this.#buttons === 0 || this.#at === null) return;
    this.buttonsAt(this.#at.x, this.#at.y, 0);
  }
}

/** A wheel event's deltas in pixels: lines count 19 px, pages the canvas's CSS size. */
export function wheelPixels(
  deltaX: number,
  deltaY: number,
  deltaMode: number,
  page: { width: number; height: number },
): { dx: number; dy: number } {
  switch (deltaMode) {
    case 1:
      return { dx: deltaX * LINE_PX, dy: deltaY * LINE_PX };
    case 2:
      return { dx: deltaX * page.width, dy: deltaY * page.height };
    default:
      return { dx: deltaX, dy: deltaY };
  }
}

/** The arrow a remote pointer shows without a shape: its tip at the position. */
export const ARROW = { width: 12, height: 19 } as const;

/** Where a remote pointer is drawn, in desktop pixels (1 CSS px each, as the canvas). */
export interface PointerBox {
  left: number;
  top: number;
  width: number;
  height: number;
  /** No shape (or a 0 × 0 one): the arrow, its tip at the position. */
  arrow: boolean;
}

/** A watched desktop's pointer at (x, y): the session's cursor shape with
 * its hotspot at the position; with no shape, or a 0 × 0 one, a 12 × 19 arrow with its tip
 * there. */
export function remotePointerBox(
  shape: { width: number; height: number; hot_x: number; hot_y: number } | null,
  x: number,
  y: number,
): PointerBox {
  if (shape === null || shape.width === 0 || shape.height === 0) {
    return { left: x, top: y, width: ARROW.width, height: ARROW.height, arrow: true };
  }
  return { left: x - shape.hot_x, top: y - shape.hot_y, width: shape.width, height: shape.height, arrow: false };
}

/** Sizes `canvas` to `box` and paints the pointer in it: `shape`'s pixels, or the arrow. */
export function paintPointer(
  canvas: HTMLCanvasElement,
  shape: { width: number; height: number; pixels: ArrayLike<number> } | null,
  box: PointerBox,
): void {
  canvas.width = box.width;
  canvas.height = box.height;
  const c = canvas.getContext('2d');
  if (c === null) return;
  if (box.arrow || shape === null) drawArrow(c);
  else c.putImageData(new ImageData(new Uint8ClampedArray(shape.pixels), shape.width, shape.height), 0, 0);
}

/** The pixels of `shape` that invert what is under them (SWP's transparent white: an XOR cursor's),
 * opaque white, and the rest clear: the layer blended `difference` over the desktop. Null when
 * none inverts. */
export function invertLayer(pixels: ArrayLike<number>): Uint8ClampedArray<ArrayBuffer> | null {
  let layer: Uint8ClampedArray<ArrayBuffer> | null = null;
  for (let i = 0; i + 3 < pixels.length; i += 4) {
    if (invertingPixel(pixels, i)) {
      layer ??= new Uint8ClampedArray(pixels.length);
      layer.fill(255, i, i + 4);
    }
  }
  return layer;
}

/**
 * A pointer drawn over the desktop: a watched session's (the remote pointer), and the drawn
 * cursor (design §9), a shape CSS can't show or the cursor under pointer lock.
 *
 * - A layer the size of the shown canvas, over it, clips what it draws to the desktop, so that a
 *   pointer at its edge never makes the panel scroll. It takes none of the pointer's events.
 * - In it, the shape's pixels on one canvas (`canvas`), and its inverting pixels in white on
 *   another, blended `difference`: they invert the desktop's pixels under them, as the host's own
 *   XOR cursor does. A layer that isn't a stacking context keeps the desktop their backdrop.
 */
export class PointerOverlay {
  /** The shape's pixels (the arrow without one). */
  readonly canvas: HTMLCanvasElement;
  readonly #layer: HTMLDivElement;
  readonly #invert: HTMLCanvasElement;
  /** The shape last painted, so that an unchanged one isn't painted again. */
  #painted: object | null | undefined = undefined;

  /** An overlay in `root`, hidden; `testId` names its canvas. */
  constructor(root: HTMLElement, testId: string) {
    this.#layer = document.createElement('div');
    this.#layer.className = 'pointer-layer';
    this.#layer.hidden = true;
    this.canvas = document.createElement('canvas');
    this.canvas.className = 'pointer-overlay';
    this.canvas.dataset['testid'] = testId;
    this.#invert = document.createElement('canvas');
    this.#invert.className = 'pointer-overlay pointer-invert';
    this.#invert.dataset['testid'] = `${testId}-invert`;
    this.#invert.hidden = true;
    this.#layer.append(this.canvas, this.#invert);
    root.append(this.#layer);
  }

  /** Whether it is hidden. */
  get hidden(): boolean {
    return this.#layer.hidden === true;
  }

  hide(): void {
    this.#layer.hidden = true;
  }

  /** Covers `over`, the shown canvas, where it is now: at each `show`, and while it shows, when
   * the canvas's size or place changed (a new size's picture, a box that fits it anew, a desktop
   * that stands in its box's middle), so that the layer is never left larger than the canvas, or
   * beside it. */
  place(over: HTMLElement): void {
    if (this.#layer.hidden) return;
    const layer = this.#layer.style;
    layer.left = `${over.offsetLeft}px`;
    layer.top = `${over.offsetTop}px`;
    layer.width = `${over.offsetWidth}px`;
    layer.height = `${over.offsetHeight}px`;
  }

  /** Shows `shape` at `box` over `over`, the shown canvas: a shape's pixels are desktop pixels,
   * at `k` to a CSS px; the arrow keeps its CSS size. */
  show(shape: { width: number; height: number; pixels: ArrayLike<number> } | null, box: PointerBox, k: number, over: HTMLElement): void {
    this.#layer.hidden = false;
    this.place(over);
    const width = `${box.arrow ? box.width : box.width / k}px`;
    const height = `${box.arrow ? box.height : box.height / k}px`;
    if (this.#painted !== shape) {
      this.#painted = shape;
      paintPointer(this.canvas, shape, box);
      const invert = box.arrow || shape === null ? null : invertLayer(shape.pixels);
      this.#invert.hidden = invert === null;
      if (invert !== null && shape !== null) {
        this.#invert.width = box.width;
        this.#invert.height = box.height;
        this.#invert.getContext('2d')?.putImageData(new ImageData(invert, shape.width, shape.height), 0, 0);
      }
    }
    const transform = `translate(${box.left / k}px, ${box.top / k}px)`;
    for (const c of [this.canvas, this.#invert]) {
      c.style.width = width;
      c.style.height = height;
      c.style.transform = transform;
    }
  }

  /** Moves to the place its next `show` gives over `ms`, not at once (Follow along's glide). */
  glide(ms: number): void {
    const canvases = [this.canvas, this.#invert];
    for (const c of canvases) c.style.transition = `transform ${ms}ms ease-out`;
    setTimeout(() => {
      for (const c of canvases) c.style.transition = '';
    }, ms);
  }

  /** Paints the shape again at its next `show` (the factor it shows at changed). */
  repaint(): void {
    this.#painted = undefined;
  }
}

/** The arrow a remote pointer shows without a shape: black outline, white fill, its tip at the
 * box's top left. */
function drawArrow(c: CanvasRenderingContext2D): void {
  c.clearRect(0, 0, ARROW.width, ARROW.height);
  c.beginPath();
  c.moveTo(0.5, 0.5);
  c.lineTo(0.5, 16.5);
  c.lineTo(4.5, 12.5);
  c.lineTo(7.5, 18.5);
  c.lineTo(9.5, 17.5);
  c.lineTo(6.5, 11.5);
  c.lineTo(11.5, 11.5);
  c.closePath();
  c.fillStyle = '#ffffff';
  c.fill();
  c.strokeStyle = '#000000';
  c.lineWidth = 1;
  c.stroke();
}
