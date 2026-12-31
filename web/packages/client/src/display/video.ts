// The video rules (crates/salsa-proto/README.md §6c) and the draw geometry of
// a V stream. Pure, with no WebCodecs, so it runs under `node --test`; the display worker
// (worker.ts) decodes and draws what it allows.
//
// 1. An attachment's first video message is a `VideoConfig`, a `Still` or a `Screen`.
// 2. The first `VideoFrame` after each `VideoConfig` has `key` true.
// 3. `VideoFrame.frame` is greater than the last one received.
// 4. The decoder accepts the codec and decodes every frame: the worker's to check.
// 5. After a `Still`, a `VideoFrame` comes only after a new `VideoConfig`: a still ends the video
//    stream.
// 6. A `stills` attachment gets no `VideoConfig` and no `VideoFrame`.
//
// A `Screen` (the desktop's first picture as it is) is drawn before the attachment's first
// `VideoConfig`, or between a `VideoConfig` of its size and that stream's first frame, and
// dropped anywhere else: it breaks no rule, and it is no frame of any stream.
//
// A closed stream (`close()`) drops channel 17's frames until the next `VideoConfig`: after the page
// went away, after Chromium reclaimed the decoder, and from each display `Epoch` on. Over
// WebTransport channels 16 and 17 ride separate streams, so a V frame the server sent before an
// `Epoch` that returns the slot to passthrough can arrive after it (README §3a). A still is drawn
// while the stream is closed for the page's return (the server masks the wait for a key frame with
// one), but not after an `Epoch`, whose path owns the canvas until a `VideoConfig`.

import type { Exact, Screen, Still, VideoColor, VideoConfig, VideoMessage } from '../swp/index.ts';

/** The colour of the gateway's video unless its `VideoConfig` says otherwise: BT.709 primaries,
 * sRGB transfer, BT.709 matrix, full range. V's decoder is configured with it, and so is
 * passthrough's H.264 (h264.ts): RDP's AVC is BT.709 at full range, which the gateway's SPS
 * rewrite tags too. */
export const COLOR_SPACE: VideoColorSpaceInit = {
  primaries: 'bt709',
  transfer: 'iec61966-2-1',
  matrix: 'bt709',
  fullRange: true,
};

/** BT.601's colour at limited range: the GPU broker's stream, as NVENC
 * converts RGB. Primaries and transfer stay BT.709's and sRGB's; the matrix is SMPTE 170M. */
export const COLOR_SPACE_BT601_LIMITED: VideoColorSpaceInit = {
  primaries: 'bt709',
  transfer: 'iec61966-2-1',
  matrix: 'smpte170m',
  fullRange: false,
};

/** The colour a V decoder is configured with, from its `VideoConfig.color`: absent or
 * `bt709-full` is {@link COLOR_SPACE}. Passthrough's H.264 keeps COLOR_SPACE. */
export function colorSpaceOf(color: VideoColor | undefined): VideoColorSpaceInit {
  return color === 'bt601-limited' ? COLOR_SPACE_BT601_LIMITED : COLOR_SPACE;
}

/** The hardware acceleration a decoder is configured with, V's and passthrough's H.264 alike:
 * `prefer-hardware` if `isConfigSupported` accepts `base` with it, else `no-preference`; null when
 * neither is supported or the probe throws. */
export async function probeAcceleration(
  isConfigSupported: (config: VideoDecoderConfig) => Promise<{ supported?: boolean }>,
  base: VideoDecoderConfig,
): Promise<'prefer-hardware' | 'no-preference' | null> {
  try {
    for (const acceleration of ['prefer-hardware', 'no-preference'] as const) {
      if ((await isConfigSupported({ ...base, hardwareAcceleration: acceleration })).supported === true) {
        return acceleration;
      }
    }
  } catch {
    return null;
  }
  return null;
}

/** A message broke video rule `rule`: the connection closes with 4000. */
export class VideoError extends Error {
  readonly rule: number;

  constructor(rule: number, detail: string) {
    super(`rule ${rule}: ${detail}`);
    this.rule = rule;
  }
}

/** How a stream's decoded frames are drawn: their top-left picture onto the whole surface. */
export interface DrawGeometry {
  /** The canvas: the desktop's surface. */
  width: number;
  height: number;
  /** The part of each decoded frame that is the picture. */
  pictureWidth: number;
  pictureHeight: number;
  /** The decoder's coded size: the picture's sides rounded up to even. */
  codedWidth: number;
  codedHeight: number;
}

export function drawGeometry(c: VideoConfig): DrawGeometry {
  const even = (n: number) => n + (n % 2);
  return {
    width: c.width,
    height: c.height,
    pictureWidth: c.picture_width,
    pictureHeight: c.picture_height,
    codedWidth: even(c.picture_width),
    codedHeight: even(c.picture_height),
  };
}

/** The box of a frame's `coded` rects within a `width` × `height` picture: x, y, width and height,
 * each even (a 4:2:0 frame's chroma has one sample for two pixels each way) but for a side cut at
 * the picture's odd edge. Null when the rects leave nothing of the picture, or their box is over
 * half of it. The worker draws a frame's box from a view of the frame that is the box alone: a
 * browser that draws a frame in software converts the whole of what it is handed to RGB first,
 * a megapixel of a 1280 × 800 desktop for a 480 × 360 video in a window. */
export function codedBox(coded: readonly (readonly [number, number, number, number])[], width: number, height: number): [number, number, number, number] | null {
  let [x0, y0, x1, y1] = [width, height, 0, 0];
  for (const [x, y, w, h] of coded) {
    x0 = Math.min(x0, x);
    y0 = Math.min(y0, y);
    x1 = Math.max(x1, Math.min(x + w, width));
    y1 = Math.max(y1, Math.min(y + h, height));
  }
  x0 -= x0 % 2;
  y0 -= y0 % 2;
  x1 = Math.min(x1 + (x1 % 2), width);
  y1 = Math.min(y1 + (y1 % 2), height);
  if (x1 <= x0 || y1 <= y0 || (x1 - x0) * (y1 - y0) * 2 > width * height) return null;
  return [x0, y0, x1 - x0, y1 - y0];
}

/** A frame shown this long after it arrived is late: a frame and a half of a 30 a second
 * stream, where a decoder that keeps up shows one within a few ms. */
export const LATE_MS = 50;
/** Every frame late for this long is a decoder, or a page, that doesn't keep up with the stream:
 * the server is told (`VideoLate`), and again each time as much has passed while it lasts. A
 * page that stalled a moment shows what queued meanwhile within a few ms of each other, and is
 * on time again before this. */
export const LATE_FOR_MS = 200;
/** `VideoLate.ms`'s largest value (swp/feedback.ts). */
const MOST_LATE_MS = 10_000;

/** Whether the frames are shown late (README §6e, `VideoLate`): pure, for `node --test`. */
export class Lateness {
  /** When the frames began to be late, or when the server was last told. */
  #since: number | null = null;

  /** A frame that arrived at `arrived` was shown at `now` (both ms): how late to tell the server
   * it was, or null when there is nothing to tell. */
  shown(arrived: number, now: number): number | null {
    const late = now - arrived;
    if (late < LATE_MS) {
      this.#since = null;
      return null;
    }
    this.#since ??= now;
    if (now - this.#since < LATE_FOR_MS) return null;
    this.#since = now;
    return Math.min(Math.round(late), MOST_LATE_MS);
  }

  /** A new stream, or a page that shows nothing: no frame is late. */
  reset(): void {
    this.#since = null;
  }
}

/** How a still is drawn: the canvas is the surface, and the whole image is scaled
 * over it, as `drawImage(bitmap, 0, 0, width, height, 0, 0, surface_width, surface_height)`. */
export interface StillGeometry {
  /** The canvas: the desktop's surface. */
  width: number;
  height: number;
  /** The image's size. */
  imageWidth: number;
  imageHeight: number;
}

export function stillGeometry(s: Still): StillGeometry {
  return { width: s.surface_width, height: s.surface_height, imageWidth: s.width, imageHeight: s.height };
}

/** What a message that keeps the rules does. */
export type VideoStep =
  | { type: 'config'; config: VideoConfig; geometry: DrawGeometry }
  | { type: 'frame'; frame: number; key: boolean; refine: boolean; data: Uint8Array; coded?: [number, number, number, number][] }
  | { type: 'exact'; exact: Exact }
  | { type: 'screen'; screen: Screen }
  | { type: 'still'; still: Still; geometry: StillGeometry }
  | { type: 'drop' };

export class VideoRules {
  /** What the stream's last message started: nothing yet, a still, or a `VideoConfig`'s stream. */
  #state: 'none' | 'still' | 'config' = 'none';
  #awaitsKey = false;
  #lastFrame = 0;
  #closed: 'open' | 'away' | 'epoch' = 'open';
  #stills = false;
  /** The stream's surface, from its `VideoConfig`. */
  #surface: [number, number] = [0, 0];

  /** A new attachment: its first video message must be a `VideoConfig` or a `Still`. A `stills`
   * attachment takes stills alone. */
  begin(stills = false): void {
    this.#state = 'none';
    this.#awaitsKey = false;
    this.#lastFrame = 0;
    this.#closed = 'open';
    this.#stills = stills;
  }

  /** The stream stops: every frame is dropped until the next `VideoConfig` starts it again. After
   * a display `Epoch` (`epoch` true), stills are dropped too. */
  close(epoch = false): void {
    if (epoch || this.#closed !== 'epoch') this.#closed = epoch ? 'epoch' : 'away';
  }

  /** Checks one message against rules 1–3, 5 and 6, before anything acts on it. */
  apply(m: VideoMessage): VideoStep {
    if (this.#stills && m.type !== 'Still') throw new VideoError(6, `a ${m.type} on a stills attachment`);
    if (m.type === 'Still') {
      if (this.#closed === 'epoch') return { type: 'drop' };
      this.#state = 'still';
      this.#awaitsKey = false;
      return { type: 'still', still: m, geometry: stillGeometry(m) };
    }
    if (m.type === 'VideoConfig') {
      this.#closed = 'open';
      this.#state = 'config';
      this.#awaitsKey = true;
      this.#surface = [m.width, m.height];
      return { type: 'config', config: m, geometry: drawGeometry(m) };
    }
    if (this.#closed !== 'open') return { type: 'drop' };
    // The whole picture as it is, ahead of the stream's own: under the key frame that follows.
    // Before any config it says the surface's size itself; after one, it is that config's
    // surface or it has no place, as it has none after a frame or a still.
    if (m.type === 'Screen') {
      const ahead = this.#state === 'none';
      const fits = this.#state === 'config' && this.#awaitsKey && m.width === this.#surface[0] && m.height === this.#surface[1];
      return ahead || fits ? { type: 'screen', screen: m } : { type: 'drop' };
    }
    // A part of the picture as it is, over the stream's: with no picture of the stream's under
    // it (before its key frame, or after a still), there is nothing to draw it over.
    if (m.type === 'Exact') {
      return this.#state === 'config' && !this.#awaitsKey ? { type: 'exact', exact: m } : { type: 'drop' };
    }
    // A frame stream's droppable access unit (README §3a): decoded right after the frame it
    // follows, or not at all. One that came late (a newer frame is decoded) or early (the one it
    // follows hasn't come) is dropped, and breaks no rule.
    if (m.after !== undefined) {
      if (this.#state !== 'config' || this.#awaitsKey || m.after !== this.#lastFrame || m.frame <= m.after) {
        return { type: 'drop' };
      }
    }
    if (this.#state === 'none') throw new VideoError(1, `frame ${m.frame} before any VideoConfig`);
    if (this.#state === 'still') throw new VideoError(5, `frame ${m.frame} after a still, before a VideoConfig`);
    if (this.#awaitsKey && !m.key) throw new VideoError(2, `frame ${m.frame} after a VideoConfig isn't a key frame`);
    if (m.frame <= this.#lastFrame) throw new VideoError(3, `frame ${m.frame} after ${this.#lastFrame}`);
    this.#awaitsKey = false;
    this.#lastFrame = m.frame;
    return { type: 'frame', frame: m.frame, key: m.key, refine: m.refine, data: m.data, ...(m.coded === undefined ? {} : { coded: m.coded }) };
  }
}
