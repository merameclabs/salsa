// Messages to and from the display worker,
// and between it and the Progressive pool's workers.

import type { CheckpointPicture, NoCheckpoint } from '../player/checkpoint.ts';
import type { Egress, StillReason, VideoColor } from '../swp/index.ts';

/** The net worker → the display worker, over the port the page gave them: a new desktop
 * attachment, each display-channel (16) and video-channel (17) message's payload, and the
 * attachment's end. The display channel's come as `messages`: the payloads one read of the link
 * gave, in order, each in its own buffer. */
export type FromNet =
  /** An attachment begins; one that `continues` the display stream keeps its state.
   * `passthrough`: it asked for passthrough, so a single-surface stream on channel 16 is a vnc
   * passthrough primary's (Tight's JPEG), not rects. */
  | { type: 'begin'; continues?: boolean; stills?: boolean; passthrough?: boolean }
  | { type: 'messages'; payloads: Uint8Array[] }
  /** A desktop was asked for with passthrough: its codecs' payloads are a sign-in away, and the
   * display worker warms the codecs meanwhile (`warm.ts`). */
  | { type: 'warm' }
  /** `at`: when it arrived, in ms of `performance.timeOrigin + performance.now()`, a clock the
   * two workers share. */
  | { type: 'video'; payload: Uint8Array; at: number }
  | { type: 'end' };

/** The display worker → the net worker, over the same port: the attachment's frame `frame` was
 * presented; or its V frame `frame` was shown `ms` after it arrived, as those before it for a
 * while (video.ts, `Lateness`). `attachment` counts the `begin`s each side has seen, so a present
 * of an attachment that has ended is never reported for the next. */
export type ToNet = { type: 'presented'; frame: number; attachment: number } | { type: 'late'; frame: number; ms: number; attachment: number };

/** The display worker → a Progressive pool worker. */
export type ToCodec =
  | { type: 'module'; module: WebAssembly.Module }
  | { type: 'epoch' }
  | { type: 'begin' }
  | { type: 'end' }
  | { type: 'delete'; surface: number }
  | { type: 'decode'; id: number; surface: number; width: number; height: number; payload: Uint8Array };

/** A Progressive pool worker → the display worker: a part's packed tiles, or why it failed. */
export type FromCodec =
  | { type: 'tiles'; id: number; packed: Uint8Array }
  | { type: 'error'; id: number; message: string };

/** What a passthrough attachment's display reports: the test hook's
 * `desktopStats().passthrough`. */
export interface PassthroughStats {
  frames: number;
  pool: number;
  output: [number, number] | null;
  codecs: Record<string, number>;
  frame_ms: { n: number; p50: number | null; p95: number | null };
  renderer: string | null;
  /** Frames applied and never drawn, since a later one was waiting (fast-forward). */
  skipped: number;
  /** The H.264 decoders open now, and since the attachment's start the views decoded
   * (main and auxiliary), the most views a decoder held when a message's first chunk went, each
   * view's chunk-to-picture time, the newest configuration's codec and acceleration, and the
   * watchdog's firings. */
  h264: {
    decoders: number;
    views: number;
    main: number;
    aux: number;
    lag_max: number;
    decode_ms: { n: number; p50: number | null; p95: number | null };
    codec: string | null;
    acceleration: 'prefer-hardware' | 'no-preference' | null;
    timeouts: number;
  };
  /** The display stream's messages held since its `Epoch`, and the attachments that
   * continued it after a resume. */
  displaySeq?: number;
  resumes?: number;
}

/** A replay's result: the composite's RGB SHA-256 after each FrameEnd, and why it
 * stopped early, if it did. With the `lastRgb` option, the last composite's RGB bytes,
 * rows top to bottom, base64; null without it, or when no frame ended. */
export interface ReplayResult {
  shas: string[];
  error: string | null;
  lastRgb: { width: number; height: number; rgb: string } | null;
}
/** The test hook's replay options: `lastRgb` asks for the last composite's RGB. */
export interface ReplayOptions {
  lastRgb?: boolean;
}
/** The page → the display worker. */
export type ToDisplay =
  /** The desktop canvases, transferred once per page: the 2D one for V and rects, and the WebGL2
   * one for passthrough; the port to the net worker; and a port to each Progressive
   * pool worker. `compose` is `salsa.compose` in the page's storage (`gl` or `2d`),
   * which names the passthrough compositor whatever the browser's WebGL is (software-gl.ts). */
  | { type: 'init'; canvas: OffscreenCanvas; gl: OffscreenCanvas; port: MessagePort; pool: MessagePort[]; compose?: string | null }
  /** The size the desktop about to be opened last had (surface-memory.ts): the 2D canvas takes
   * it while it has shown nothing, so that the page lays it out before the first picture. With
   * `gl`, the size a passthrough open asks its host for, which the passthrough canvas takes. */
  | { type: 'size'; width: number; height: number; gl?: boolean }
  /** The WASM codecs, compiled by the page once (null when they don't compile): for the display
   * worker and, through it, the pool. */
  | { type: 'codecs'; module: WebAssembly.Module | null }
  /** The test hook's replay of a `.swpd` file's messages, as an attachment of its own. */
  | { type: 'replay'; id: number; swpd: Uint8Array; lastRgb: boolean }
  /** The surface's SHA-256 (hex) of its RGB bytes and its size, as `answer` with this id: the
   * display model's over rects, the canvas's over V. */
  | { type: 'snapshot'; id: number }
  /** What the canvas shows, as `answer` with this id. */
  | { type: 'rgb'; id: number }
  /** A look at what the canvas shows, for the app's page: as `answer` with this id. */
  | { type: 'look'; id: number; ask: LookAsk; asked: number }
  /** Where the looks of a demonstration (those with `typed`) show what was typed in `fields`, as
   * `answer` with this id; null lets them go, and the next look begins another. */
  | { type: 'covers'; id: number; fields: readonly number[] | null }
  /** The page's lifecycle: whether pictures are drawn (off while hidden), draw the
   * current picture now (shown again), and close the video decoder (away). */
  | { type: 'presenting'; on: boolean }
  | { type: 'presentNow' }
  | { type: 'closeDecoder' }
  /** The test hook: the decoder reclaimed as Chromium does it, and the WebGL context
   * lost (and restored 200 ms later). */
  | { type: 'reclaimDecoder' }
  | { type: 'loseGl' }
  /** The desktop player's attachment. Every path starts again and both
   * canvases go black; its presents go to the page alone. */
  | { type: 'playBegin' }
  /** Display payloads (a recording's `display` records), applied in order; transferred. */
  | { type: 'play'; payloads: Uint8Array[] }
  /** Answered with `drained` once every payload sent before it is applied, passthrough's decodes
   * included. */
  | { type: 'drain'; id: number }
  /** A recording's display checkpoint, its body whole (player/checkpoint.ts), read and drawn here,
   * off the page's thread: answered with `checkpoint` with this id. Transferred. */
  | { type: 'checkpoint'; id: number; body: Uint8Array };

/** A snapshot of the surface (the composite, over passthrough): null when there is none. */
export type Snapshot = { width: number; height: number; rgbSha256: string } | null;

/** The canvas's pixels: RGB bytes, rows top to bottom, base64; null before anything was drawn. */
export type CanvasRgb = { width: number; height: number; rgb: string } | null;

/** What a look is asked for: `fit`, the most the picture measures; `at`, a point to show the part
 * around; `typed`, how many characters were typed since the look before the typing began (`digit`: one, a digit); `goesOn`,
 * that more of it may come, so that the next look is compared with that same one; `field`, what its
 * covers are told by. */
export interface LookAsk {
  readonly fit: readonly [number, number];
  readonly at?: readonly [number, number] | undefined;
  readonly typed?: number | undefined;
  readonly digit?: boolean | undefined;
  readonly goesOn?: boolean | undefined;
  readonly field?: number | undefined;
}

/** What the canvas shows, as PNGs in base64: scaled down to fit (`scale`, each way), and the part
 * around the point; and whether the screen hid what was typed. */
export interface Look {
  readonly png: string;
  readonly scale: readonly [number, number];
  readonly part: string | null;
  readonly hid: boolean;
}

/** A part of a look's picture that shows what was typed in `field`. */
export interface Cover {
  readonly field: number;
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

/** The configured V stream, as the test hook reports it. */
export interface VideoStream {
  codec: string;
  width: number;
  height: number;
  pictureWidth: number;
  pictureHeight: number;
  acceleration: 'prefer-hardware' | 'no-preference';
  /** The colour the decoder was configured with, from the VideoConfig. */
  color: VideoColor;
}

/** The display worker → the page. `at` is `performance.timeOrigin + performance.now()`, so the
 * worker's and the page's times compare. */
export type FromDisplay =
  | { type: 'epoch'; epoch: number }
  /** The surface's size: at a `CreateSurface`, and at a `VideoConfig`. */
  | { type: 'surface'; width: number; height: number; gl?: boolean }
  /** A picture went onto the canvas. `refine` and `key`: a V frame's flags (false over rects). */
  | { type: 'present'; frame: number; at: number; refine: boolean; key: boolean }
  /** The worker took a `presenting`, posted as it does: every `present` before this one
   * was decided before it, and every one after it, under it. */
  | { type: 'presenting'; on: boolean }
  /** The egress of the attachment's first present, and of any after it that changes it; `gl`:
   * its pictures are on the WebGL canvas (passthrough's layout), not the 2D one. */
  | { type: 'egress'; egress: Egress; gl: boolean }
  /** The rects path decoded a JPEG (Tight's, a vnc passthrough primary's). */
  | { type: 'jpeg' }
  /** A V stream's decoder is configured. */
  | { type: 'video'; stream: VideoStream }
  /** A still went onto the canvas (`drawn`), or arrived while the page was hidden and
   * waits for it (`drawn` false); `width` × `height` is the image. Stills aren't presents. */
  | { type: 'still'; source: number; reason: StillReason; at: number; width: number; height: number }
  /** A still that didn't decode as an image, dropped. */
  | { type: 'stillFailed' }
  /** A `Screen` went onto the canvas: the desktop's first picture as it is, ahead of its
   * stream's key frame. It isn't a present. */
  | { type: 'screen'; at: number }
  /** A message broke a display or video rule: the page has the connection closed with 4000. */
  | { type: 'invalid'; reason: string }
  /** The answer to the ask with this id: a `snapshot`'s, an `rgb`'s, a `look`'s, a `covers`' or a `replay`'s. */
  | { type: 'answer'; id: number; answer: Snapshot | CanvasRgb | Look | readonly Cover[][] | ReplayResult }
  /** The WebGL2 context, made at `init`: whether there is one, and its renderer. */
  | { type: 'gl'; webgl2: boolean; renderer: string | null }
  /** The codecs module was instantiated (or not), and the pool's size. */
  | { type: 'codecs'; wasm: boolean; pool: number }
  /** A passthrough present's stats. */
  | { type: 'passthrough'; stats: PassthroughStats | null }
  /** Every payload `play` sent before the `drain` with this id is applied. */
  | { type: 'drained'; id: number }
  /** The checkpoint asked for with this id: its picture (whose pixels are transferred), or none,
   * or why its body is broken (`CheckpointError`'s message). */
  | { type: 'checkpoint'; id: number; answer: CheckpointPicture | NoCheckpoint | { readonly error: string } }
  /** The page lost its picture: a reclaimed decoder, or a lost WebGL context. */
  | { type: 'lost' };
