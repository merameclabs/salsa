// The passthrough path, in the display worker: a layout epoch's messages go
// through the layout model, which checks every rule before anything is drawn, and its operations
// reach the compositor strictly in message order.
//
// - **Decoding:** zstd-raw with `decompressExact`; uncompressed, planar, clearcodec and alpha with
//   the epoch's `Decoders` (the WASM codecs), as each message arrives; Progressive across the pool,
//   started as it arrives. A payload that doesn't decode breaks rule 6, before it is drawn.
// - **Order:** each operation is a step of one chain. A step after a Progressive payload waits until
//   that payload's tiles are applied, so the pool can't reorder a frame, and a frame presents only
//   when all its operations are done.
// - **Attachments:** each starts the chain and the model again; what an earlier one left in flight
//   is dropped. A resume that continues the display stream keeps all of it.
// - **H.264**: an avc payload's views are checked as it arrives (`avc_views`, rule 6;
//   rule 8 in h264.ts) and go to their surface's decoder at once; its step waits for its main
//   views' pictures, as a Progressive payload's waits for its tiles, draws each one's region rects
//   and closes it. An `Epoch` closes every surface's decoder in its turn, a `DeleteSurface` (or a
//   `CreateSurface`) that surface's, and a new attachment all of them. A decoder that fails, or a
//   view with no picture in time, loses the picture (`Hooks.lost`) rather than breaking a rule.
// - **Presents**: a `FrameEnd` with a later one already waiting behind it isn't presented
//   (fast-forward.ts), and nothing is drawn while the page is hidden. Every operation is still
//   applied, in order. A hidden page reports each frame it applies, since it shows nothing.

import { Decoders, avc_views, progressive_split } from './codecs/salsa_codecs.js';
import type { Composite, Compositor } from './compositor.ts';
import { type DecoderApi, type Drawn, H264, H264Closed, unpackViews, webCodecs } from './h264.ts';
import { LayoutModel, type Op } from './layout.ts';
import { FastForward } from './fast-forward.ts';
import { DisplayError } from './model.ts';
import type { Pool } from './pool.ts';
import type { PassthroughStats } from './protocol.ts';
import { decompressExact } from './zstd.ts';
import {
  CODEC_ALPHA,
  CODEC_AVC420,
  CODEC_AVC444,
  CODEC_AVC444V2,
  CODEC_CLEARCODEC,
  CODEC_PLANAR,
  CODEC_PROGRESSIVE,
  CODEC_UNCOMPRESSED,
  CODEC_ZSTD_RAW,
  type DisplayMessage,
} from '../swp/display.ts';

/** The codecs' names, as the stats count them. */
const CODEC_NAMES: Record<number, string> = {
  [CODEC_ZSTD_RAW]: 'zstd-raw',
  [CODEC_UNCOMPRESSED]: 'uncompressed',
  [CODEC_PLANAR]: 'planar',
  [CODEC_CLEARCODEC]: 'clearcodec',
  [CODEC_PROGRESSIVE]: 'progressive',
  [CODEC_ALPHA]: 'alpha',
  [CODEC_AVC420]: 'avc420',
  [CODEC_AVC444]: 'avc444',
  [CODEC_AVC444V2]: 'avc444v2',
};

/** What the passthrough path draws with: the compositor, or a test's fake. */
export type Gl = Pick<
  Compositor,
  | 'reset'
  | 'output'
  | 'create'
  | 'delete'
  | 'place'
  | 'fill'
  | 'copy'
  | 'store'
  | 'paste'
  | 'evict'
  | 'upload'
  | 'uploadTiles'
  | 'drawVideo'
  | 'present'
  | 'composite'
  | 'renderer'
>;

/** A message's H.264 pictures, until its step draws them: closed by whoever takes them last. */
interface Pictures {
  drawn: Drawn<VideoFrame>[] | null;
  done: boolean;
}

/** How many frames' times the stats keep. */
const FRAME_TIMES = 1000;

/** What an attachment's presents and failures reach. */
export interface Hooks {
  /** Frame `frame` was applied: `shown`, the canvas shows it; otherwise the page is hidden and
   * draws nothing, and the frame counts as presented all the same. */
  presented(frame: number, shown: boolean): void | Promise<void>;
  /** A rule broke (`rule N: …`): nothing more is drawn until the next attachment. */
  invalid(reason: string): void;
  /** An H.264 decoder failed, or a view's picture didn't come in time. The picture is
   * lost: the caller drops the passthrough state, as for a lost WebGL context. */
  lost?(reason: string): void;
  /** Each frame is presented, without fast-forward (the test hook's replay). */
  readonly everyFrame?: boolean;
  /** The H.264 watchdog doesn't run (the desktop player's attachment, whose
   * fast-forward queues views on purpose). A decoder error still loses the picture. */
  readonly noWatchdog?: boolean;
}

/** `{n, p50, p95}` of `samples`, each to a tenth of a ms. */
export function percentiles(samples: number[]): { n: number; p50: number | null; p95: number | null } {
  const sorted = [...samples].sort((a, b) => a - b);
  const at = (p: number) =>
    sorted.length === 0 ? null : Math.round(sorted[Math.floor(((sorted.length - 1) * p) / 100)]! * 10) / 10;
  return { n: sorted.length, p50: at(50), p95: at(95) };
}

export class Passthrough {
  readonly #gl: Gl;
  readonly #pool: Pool;
  readonly #model = new LayoutModel();
  #decoders: Decoders | null = null;
  #chain: Promise<void> = Promise.resolve();
  #generation = 0;
  #broken = false;
  #hooks: Hooks;
  /** When each open frame's FrameBegin reached this worker. */
  #begun = new Map<number, number>();
  #times: number[] = [];
  #frames = 0;
  #codecs: Record<string, number> = {};
  /** Composites asked for while a frame was open: taken at the next present. */
  #waiting: ((c: Composite | null) => void)[] = [];
  #fastForward = new FastForward();
  /** Whether presents draw: false while the page is hidden. */
  #presenting = true;
  /** The newest frame applied, and whether the canvas shows it. */
  #applied = 0;
  #shown = true;
  readonly #h264: H264<VideoFrame>;
  /** Pictures decoded for steps that haven't drawn them yet. */
  #pictures = new Set<Pictures>();

  constructor(gl: Gl, pool: Pool, hooks: Hooks, decoders: DecoderApi<VideoFrame> = webCodecs) {
    this.#gl = gl;
    this.#pool = pool;
    this.#hooks = hooks;
    this.#h264 = new H264(decoders, { lost: (reason) => this.#hooks.lost?.(reason) });
  }

  /** A new attachment, whose presents and failures go to `hooks`: everything starts again, and
   * what the last one left in flight is dropped. */
  begin(hooks: Hooks): void {
    this.#generation += 1;
    this.#broken = false;
    this.#hooks = hooks;
    this.#model.begin();
    this.#pool.forget();
    this.#decoders?.free();
    this.#decoders = null;
    this.#h264.begin(hooks.noWatchdog !== true);
    for (const p of this.#pictures) {
      p.done = true;
      closeAll(p.drawn ?? []);
    }
    this.#pictures.clear();
    this.#chain = Promise.resolve();
    this.#begun.clear();
    this.#times = [];
    this.#frames = 0;
    this.#codecs = {};
    this.#fastForward.reset();
    this.#fastForward.skipped = 0;
    this.#applied = 0;
    this.#shown = true;
    for (const w of this.#waiting.splice(0)) w(null);
  }

  /** Whether presents draw: off while the page is hidden. Applying goes on. */
  set presenting(on: boolean) {
    this.#presenting = on;
  }

  /** The page shows again: the newest frame applied is drawn now, unless a frame is
   * still to come that will be. */
  presentNow(): void {
    if (this.#model.frameOpen || this.#fastForward.waiting > 0) return;
    this.#then(async () => {
      if (this.#shown || this.#applied === 0 || !this.#presenting) return;
      this.#gl.present();
      this.#shown = true;
      await this.#hooks.presented(this.#applied, true);
    });
  }

  /** One message of a layout epoch: checked now, and its operations queued in order. Throws a
   * `DisplayError` for a broken rule (rule 6 too, for a payload that doesn't decode here). */
  apply(m: DisplayMessage): void {
    for (const op of this.#model.apply(m)) this.#op(op);
  }

  /** Resolves once every operation queued so far is applied. */
  idle(): Promise<void> {
    return this.#chain;
  }

  stats(): PassthroughStats {
    const h264 = this.#h264.stats();
    return {
      frames: this.#frames,
      pool: this.#pool.size,
      output: this.#model.output,
      codecs: { ...this.#codecs },
      frame_ms: percentiles(this.#times),
      renderer: this.#gl.renderer,
      skipped: this.#fastForward.skipped,
      h264: { ...h264, decode_ms: percentiles(h264.decode_ms) },
    };
  }

  /** Away: every H.264 stream closes, as V's decoder does. How many were open, a stream
   * whose decoder is still being made, or whose close is still queued, included: the worker drops
   * the layout when any was, since a view still to come would otherwise find its stream gone. */
  closeH264(): number {
    return this.#h264.closeAll();
  }

  /** The test hook's `reclaimDecoder`: each H.264 decoder is reclaimed, as Chromium would. */
  reclaimH264(): void {
    this.#h264.reclaim();
  }

  /** The composed output, read back now: inside a present's hook, right after the present. */
  compositeNow(): Composite | null {
    return this.#gl.composite();
  }

  /** The composed output at a frame boundary, as the canvas shows it: once every frame that has
   * ended is applied, or, while a frame is open, at the next present. */
  async composite(): Promise<Composite | null> {
    if (this.#model.frameOpen) return new Promise((resolve) => this.#waiting.push(resolve));
    // The steps queued later run after this one's continuation, which takes it first.
    await this.#chain;
    return this.#gl.composite();
  }

  #then(step: () => void | Promise<void>): void {
    const generation = this.#generation;
    this.#chain = this.#chain.then(async () => {
      if (generation !== this.#generation || this.#broken) return;
      try {
        await step();
      } catch (e) {
        if (generation !== this.#generation || this.#broken) return;
        this.#broken = true;
        this.#hooks.invalid(e instanceof DisplayError ? e.message : `rule 6: ${String(e)}`);
      }
    });
  }

  #op(op: Op): void {
    const gl = this.#gl;
    switch (op.type) {
      case 'epoch': {
        // The epoch's codecs' state: ClearCodec's caches here, each pool worker's tiles, and
        // every surface's H.264 stream, whose decoder closes once the views before it are drawn.
        this.#decoders?.free();
        this.#decoders = new Decoders();
        this.#pool.epoch();
        const streams = this.#h264.detach();
        this.#then(() => {
          this.#h264.close(streams);
          gl.reset();
        });
        return;
      }
      case 'output':
        this.#then(() => gl.output(op.width, op.height));
        return;
      case 'create': {
        // A new surface starts a new H.264 stream (rule 8).
        const streams = this.#h264.detach(op.surface);
        this.#then(() => {
          this.#h264.close(streams);
          gl.create(op.surface, op.width, op.height);
        });
        return;
      }
      case 'delete': {
        this.#pool.delete(op.surface);
        const streams = this.#h264.detach(op.surface);
        this.#then(() => {
          this.#h264.close(streams);
          gl.delete(op.surface);
        });
        return;
      }
      case 'place':
        this.#then(() => gl.place(op.surface, op.x, op.y));
        return;
      case 'fill':
        this.#then(() => gl.fill(op.surface, op.color, op.rects));
        return;
      case 'copy':
        this.#then(() => gl.copy(op.source, op.rect, op.destination, op.points));
        return;
      case 'store':
        this.#then(() => gl.store(op.surface, op.slot, op.rect));
        return;
      case 'paste':
        this.#then(() => gl.paste(op.slot, op.surface, op.points));
        return;
      case 'evict':
        this.#then(() => gl.evict(op.slot));
        return;
      case 'frameBegin':
        this.#pool.begin();
        this.#begun.set(op.frame, performance.now());
        return;
      case 'frameEnd': {
        this.#pool.end();
        const begun = this.#begun.get(op.frame);
        this.#begun.delete(op.frame);
        if (this.#hooks.everyFrame !== true) this.#fastForward.arrived();
        this.#then(async () => {
          // Fast-forward: only the last of the frames waiting is drawn, and only while shown.
          const last = this.#hooks.everyFrame === true || this.#fastForward.turn();
          const shown = last && this.#presenting;
          if (shown) gl.present();
          this.#applied = op.frame;
          this.#shown = shown;
          if (this.#waiting.length > 0) {
            const c = gl.composite();
            for (const w of this.#waiting.splice(0)) w(c);
          }
          this.#frames += 1;
          if (begun !== undefined) {
            this.#times.push(performance.now() - begun);
            if (this.#times.length > FRAME_TIMES) this.#times.shift();
          }
          // A skipped frame gets no Presented: the next one covers it. A hidden page reports each.
          if (shown || !this.#presenting) await this.#hooks.presented(op.frame, shown);
        });
        return;
      }
      case 'codec':
        this.#codec(op);
        return;
    }
  }

  #codec(op: Extract<Op, { type: 'codec' }>): void {
    const gl = this.#gl;
    const [x, y, w, h] = op.rect;
    const name = CODEC_NAMES[op.codec] ?? String(op.codec);
    this.#codecs[name] = (this.#codecs[name] ?? 0) + 1;
    if (op.codec === CODEC_AVC420 || op.codec === CODEC_AVC444 || op.codec === CODEC_AVC444V2) {
      this.#avc(op, name);
      return;
    }
    if (op.codec === CODEC_PROGRESSIVE) {
      let tiles;
      try {
        tiles = this.#pool.decode(op.surface, op.size[0], op.size[1], op.payload, progressive_split);
      } catch (e) {
        throw new DisplayError(6, `a progressive payload that doesn't split: ${message(e)}`);
      }
      // Its failure is the step's, in its turn.
      tiles.catch(() => {});
      this.#then(async () => {
        let decoded;
        try {
          decoded = await tiles;
        } catch (e) {
          throw new DisplayError(6, `a progressive payload that doesn't decode: ${message(e)}`);
        }
        gl.uploadTiles(op.surface, decoded);
      });
      return;
    }
    let pixels: Uint8Array | null;
    if (op.codec === CODEC_ZSTD_RAW) {
      pixels = decompressExact(op.payload, w * h * 4);
      if (pixels === null) throw new DisplayError(6, `a payload that isn't ${w * h * 4} bytes of pixels`);
      // Opaque, as every texel is (compositor.ts): the picture is R, G and B.
      for (let i = 3; i < pixels.length; i += 4) pixels[i] = 255;
    } else {
      const decoders = this.#decoders ?? (this.#decoders = new Decoders());
      try {
        pixels = decoders.decode(op.codec, w, h, op.payload);
      } catch (e) {
        throw new DisplayError(6, `a ${name} payload that doesn't decode for ${w}x${h}: ${message(e)}`);
      }
    }
    // Alpha carries opacity only, and the output is opaque: checked, and nothing drawn.
    if (op.codec === CODEC_ALPHA) return;
    const decoded = pixels;
    this.#then(() => gl.upload(op.surface, [x, y, w, h], decoded));
  }

  /** An avc payload: its views checked now (rule 6 by `avc_views`, rule 8 by the
   * surface's stream) and sent to the surface's decoder; its step draws its main views' pictures
   * at their region rects once they come, and closes each. */
  #avc(op: Extract<Op, { type: 'codec' }>, name: string): void {
    let views;
    try {
      views = unpackViews(avc_views(op.codec, op.size[0], op.size[1], op.payload));
    } catch (e) {
      throw new DisplayError(6, `an ${name} payload that breaks rule 6: ${message(e)}`);
    }
    const coming = this.#h264.views(op.surface, views);
    const pictures: Pictures = { drawn: null, done: false };
    this.#pictures.add(pictures);
    coming.then(
      (drawn) => {
        if (pictures.done) closeAll(drawn);
        else pictures.drawn = drawn;
      },
      () => {},
    );
    this.#then(async () => {
      let drawn;
      try {
        drawn = await coming;
      } catch (e) {
        // Closed under it: the picture was lost, or the attachment ended, and the chain with it.
        if (e instanceof H264Closed) return;
        throw e;
      }
      pictures.done = true;
      this.#pictures.delete(pictures);
      try {
        for (const d of drawn) this.#gl.drawVideo(op.surface, d.frame, d.rects);
      } finally {
        closeAll(drawn);
      }
    });
  }
}

/** Closes pictures no step will draw. */
function closeAll(drawn: Drawn<VideoFrame>[]): void {
  for (const d of drawn) d.frame.close();
}

function message(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}
