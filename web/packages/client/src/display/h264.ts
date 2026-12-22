// H.264 on a surface (README §6b rule 8), in the display worker: each
// surface's views form one stream, decoded in the order they arrive by one WebCodecs
// `VideoDecoder` of that surface.
//
// - **Configured** at the surface's first view (an IDR with its SPS and PPS, else rule 8): the
//   codec string and the picture's size from its SPS, `optimizeForLatency`, and V's colour space.
//   The acceleration is probed as V's is: `prefer-hardware`, else `no-preference`. An IDR whose
//   SPS gives another codec or size configures the decoder again.
// - **Each view** is one chunk, `key` for an IDR, with a timestamp that grows through the
//   attachment. Chunks go to the decoder as their message arrives. The output whose timestamp is a
//   main view's is handed back with that view's region rects, to be drawn and closed; an auxiliary
//   view's output is closed at once.
// - **What loses the picture** (the browser's limits, not the stream's): no supported
//   configuration, the decoder's `error` callback (`QuotaExceededError` included), and the
//   watchdog, a view with no output `H264_TIMEOUT_MS` after its chunk. `lost` is called once, and
//   every decoder closes. The desktop player's attachment turns the watchdog off: its
//   fast-forward queues views on purpose.
// - **Closing:** `detach` takes a surface's stream (or every one) away at once, so that the next
//   view starts a new one, and the caller closes it in its turn (`close`), after the views queued
//   before it are drawn. A new attachment, and away, close every stream still open, attached or
//   detached (`closeAll`).
// - **The lag check:** at each output, the views sent to that decoder after the output's own that
//   have no output yet. A decoder's lag is the fewest of these over its outputs: one frame out per
//   frame in reads 0, however bunched the views arrive, and a decoder that holds k frames never
//   reads less than k.
//
// The decoder is injected (`DecoderApi`), so `node --test` runs it with a fake.

import { DisplayError } from './model.ts';
import { COLOR_SPACE, probeAcceleration } from './video.ts';

/** A view with no output this long after its chunk loses the picture. */
export const H264_TIMEOUT_MS = 1000;

/** A region rect: left, top, right, bottom (right and bottom exclusive). */
export type Rect16 = [number, number, number, number];

/** One view of an avc payload, as `avc_views` gives it. */
export interface AvcView {
  main: boolean;
  /** An IDR access unit. */
  key: boolean;
  sps: boolean;
  pps: boolean;
  rects: Rect16[];
  /** The codec string and picture size of its last SPS, if it has one. */
  codec: string | null;
  picture: [number, number] | null;
  /** The access unit, Annex B. */
  data: Uint8Array;
}

/** `avc_views`' packed views (crates/salsa-codecs `codec::avc_views` has the layout). */
export function unpackViews(packed: Uint8Array): AvcView[] {
  const view = new DataView(packed.buffer, packed.byteOffset, packed.byteLength);
  const views: AvcView[] = [];
  let at = 0;
  while (at < packed.length) {
    const kind = packed[at]!;
    const flags = packed[at + 1]!;
    const count = view.getUint32(at + 2, true);
    at += 6;
    const rects: Rect16[] = [];
    for (let i = 0; i < count; i++, at += 8) {
      rects.push([view.getUint16(at, true), view.getUint16(at + 2, true), view.getUint16(at + 4, true), view.getUint16(at + 6, true)]);
    }
    const codecLength = packed[at]!;
    const codec = codecLength === 0 ? null : new TextDecoder().decode(packed.subarray(at + 1, at + 1 + codecLength));
    at += 1 + codecLength;
    const [pw, ph] = [view.getUint32(at, true), view.getUint32(at + 4, true)];
    const length = view.getUint32(at + 8, true);
    at += 12;
    views.push({
      main: kind === 0,
      key: (flags & 1) !== 0,
      sps: (flags & 2) !== 0,
      pps: (flags & 4) !== 0,
      rects,
      codec,
      picture: pw === 0 ? null : [pw, ph],
      data: packed.subarray(at, at + length),
    });
    at += length;
  }
  return views;
}

/** What the decoder's output must have: a timestamp, and a `close`. A `VideoFrame` has both. */
export interface FrameLike {
  readonly timestamp: number;
  close(): void;
}

/** What the decoders need of a `VideoDecoder`. */
export interface DecoderLike {
  readonly state: string;
  configure(config: VideoDecoderConfig): void;
  decode(chunk: unknown): void;
  close(): void;
}

/** WebCodecs, or a test's fake. */
export interface DecoderApi<F extends FrameLike> {
  isConfigSupported(config: VideoDecoderConfig): Promise<{ supported?: boolean }>;
  create(init: { output: (frame: F) => void; error: (e: DOMException) => void }): DecoderLike;
  chunk(init: { type: 'key' | 'delta'; timestamp: number; data: Uint8Array }): unknown;
}

/** The browser's `VideoDecoder`. */
export const webCodecs: DecoderApi<VideoFrame> = {
  isConfigSupported: (config) => VideoDecoder.isConfigSupported(config),
  create: (init) => new VideoDecoder(init),
  chunk: (init) => new EncodedVideoChunk(init),
};

/** A main view's picture, to draw at its region rects and then close. */
export interface Drawn<F extends FrameLike> {
  frame: F;
  rects: Rect16[];
}

/** What loses the picture reaches. */
export interface H264Hooks {
  lost(reason: string): void;
}

export interface H264Stats {
  decoders: number;
  views: number;
  main: number;
  aux: number;
  lag_max: number;
  decode_ms: number[];
  codec: string | null;
  acceleration: 'prefer-hardware' | 'no-preference' | null;
  timeouts: number;
}

/** A view in the decoder, waiting for its output. */
interface Pending<F extends FrameLike> {
  stream: H264Stream;
  main: boolean;
  rects: Rect16[];
  sent: number;
  timer: ReturnType<typeof setTimeout> | undefined;
  resolve(d: Drawn<F> | null): void;
  reject(e: Error): void;
}

/** A surface's stream: its decoder, its configuration, and the work queued behind a probe. */
export interface H264Stream {
  decoder: DecoderLike | null;
  /** The configuration asked for last: the codec string and the picture's size. */
  codec: string;
  size: [number, number];
  /** Each step (a configuration, a chunk) runs after the one before. */
  tail: Promise<void>;
  closed: boolean;
  /** Views in the decoder (their chunks sent) with no output yet. */
  outstanding: number;
  /** The decoder's lag: the fewest later views any of its outputs waited for (null before its
   * first output). */
  lag: number | null;
}

/** Why a view's picture won't come: its decoder closed, or the picture was lost. */
export class H264Closed extends Error {}

export class H264<F extends FrameLike> {
  readonly #api: DecoderApi<F>;
  readonly #hooks: H264Hooks;
  #streams = new Map<number, H264Stream>();
  /** Every stream whose decoder isn't closed yet, attached or detached. */
  #open = new Set<H264Stream>();
  #pending = new Map<number, Pending<F>>();
  #timestamp = 0;
  #lost = false;
  /** The most lag of the streams this attachment has closed. */
  #lagClosed = 0;
  #stats: H264Stats = H264.#fresh();
  /** Whether a view with no output in time loses the picture: off in the desktop player's
   * attachment, whose fast-forward queues views on purpose. */
  #watchdog = true;

  constructor(api: DecoderApi<F>, hooks: H264Hooks) {
    this.#api = api;
    this.#hooks = hooks;
  }

  static #fresh(): H264Stats {
    return { decoders: 0, views: 0, main: 0, aux: 0, lag_max: 0, decode_ms: [], codec: null, acceleration: null, timeouts: 0 };
  }

  /** The counts since the attachment's start; `decoders` is the decoders open now. */
  stats(): H264Stats {
    const open = [...this.#open];
    return {
      ...this.#stats,
      decoders: open.filter((s) => s.decoder !== null).length,
      lag_max: Math.max(this.#lagClosed, ...open.map((s) => s.lag ?? 0)),
      decode_ms: [...this.#stats.decode_ms],
    };
  }

  /** A new attachment: every stream closes, detached ones too, and the counts start again. With
   * `watchdog` false, its views have no watchdog. */
  begin(watchdog = true): void {
    this.#watchdog = watchdog;
    this.closeAll();
    this.#timestamp = 0;
    this.#lost = false;
    this.#lagClosed = 0;
    this.#stats = H264.#fresh();
  }

  /** Closes every stream still open, attached or detached (one whose close is still queued, or
   * one whose decoder a configuration probe is still making): how many there were. */
  closeAll(): number {
    const open = this.#open.size;
    this.#streams.clear();
    this.close([...this.#open]);
    return open;
  }

  /** A message's views for `surface`, as it arrives (rule 8: a surface's first view is an IDR
   * with its SPS and PPS, else a `DisplayError`). Resolves, in view order, with each main view's
   * picture and rects; rejects with `H264Closed` if the pictures won't come. */
  views(surface: number, views: AvcView[]): Promise<Drawn<F>[]> {
    let stream = this.#streams.get(surface);
    if (stream === undefined) {
      const first = views[0];
      if (first === undefined || !(first.key && first.sps && first.pps) || first.codec === null || first.picture === null) {
        throw new DisplayError(8, `the first H.264 view on surface ${surface} isn't an IDR with its SPS and PPS`);
      }
      stream = { decoder: null, codec: '', size: [0, 0], tail: Promise.resolve(), closed: false, outstanding: 0, lag: null };
      this.#streams.set(surface, stream);
      this.#open.add(stream);
    }
    const pictures: Promise<Drawn<F> | null>[] = [];
    for (const v of views) {
      if (v.key && v.codec !== null && v.picture !== null) {
        if (v.codec !== stream.codec || v.picture[0] !== stream.size[0] || v.picture[1] !== stream.size[1]) {
          this.#configure(stream, v.codec, v.picture);
        }
      }
      pictures.push(this.#send(stream, v));
    }
    return Promise.allSettled(pictures).then((all) => {
      const drawn: Drawn<F>[] = [];
      let failed: PromiseRejectedResult | undefined;
      for (const r of all) {
        if (r.status === 'rejected') failed ??= r;
        else if (r.value !== null) drawn.push(r.value);
      }
      if (failed === undefined) return drawn;
      // A view's picture won't come (its stream closed after a sibling's output, as an LC 0
      // payload's aux after its main): the pictures that came are never drawn, so close them.
      for (const d of drawn) d.frame.close();
      throw failed.reason;
    });
  }

  /** Takes surface `surface`'s stream away (or every stream, with none named): the next view
   * starts a new one. The caller closes what this returns in its turn. */
  detach(surface?: number): H264Stream[] {
    if (surface === undefined) {
      const all = [...this.#streams.values()];
      this.#streams.clear();
      return all;
    }
    const s = this.#streams.get(surface);
    if (s === undefined) return [];
    this.#streams.delete(surface);
    return [s];
  }

  /** Closes detached streams: their decoders, and their views still waiting. */
  close(streams: H264Stream[]): void {
    for (const s of streams) {
      if (s.closed) continue;
      s.closed = true;
      this.#open.delete(s);
      this.#lagClosed = Math.max(this.#lagClosed, s.lag ?? 0);
      if (s.decoder !== null && s.decoder.state !== 'closed') s.decoder.close();
      s.decoder = null;
      for (const [timestamp, p] of this.#pending) {
        if (p.stream !== s) continue;
        clearTimeout(p.timer);
        this.#pending.delete(timestamp);
        p.reject(new H264Closed('its decoder closed'));
      }
    }
  }

  /** The test hook's `reclaimDecoder`: each decoder fails as Chromium's reclamation fails it. */
  reclaim(): void {
    if (this.#open.size === 0) return;
    this.#lose('a decoder was reclaimed (QuotaExceededError)');
  }

  #configure(stream: H264Stream, codec: string, size: [number, number]): void {
    stream.codec = codec;
    stream.size = size;
    this.#step(stream, async () => {
      const base = { codec, codedWidth: size[0], codedHeight: size[1], optimizeForLatency: true };
      const acceleration = await probeAcceleration((c) => this.#api.isConfigSupported(c), base);
      if (stream.closed) return;
      if (acceleration === null) {
        this.#lose(`no decoder configuration is supported for ${codec} at ${size[0]}x${size[1]}`);
        return;
      }
      if (stream.decoder === null) {
        stream.decoder = this.#api.create({
          output: (frame) => this.#output(stream, frame),
          error: (e) => {
            if (!stream.closed) this.#lose(`the decoder failed: ${e.name}: ${e.message}`);
          },
        });
      }
      stream.decoder.configure({ ...base, hardwareAcceleration: acceleration, colorSpace: COLOR_SPACE });
      this.#stats.codec = codec;
      this.#stats.acceleration = acceleration;
    });
  }

  /** Sends a view's chunk in the stream's turn. */
  #send(stream: H264Stream, v: AvcView): Promise<Drawn<F> | null> {
    const timestamp = ++this.#timestamp;
    const picture = new Promise<Drawn<F> | null>((resolve, reject) => {
      this.#pending.set(timestamp, { stream, main: v.main, rects: v.rects, sent: 0, timer: undefined, resolve, reject });
    });
    this.#step(stream, () => {
      const p = this.#pending.get(timestamp);
      if (p === undefined || stream.decoder === null) return;
      stream.outstanding += 1;
      p.sent = performance.now();
      if (this.#watchdog) {
        p.timer = setTimeout(() => {
          this.#stats.timeouts += 1;
          this.#lose(`a view with no picture ${H264_TIMEOUT_MS} ms after its chunk`);
        }, H264_TIMEOUT_MS);
      }
      try {
        stream.decoder.decode(this.#api.chunk({ type: v.key ? 'key' : 'delta', timestamp, data: v.data }));
      } catch (e) {
        this.#lose(`the decoder refused a chunk: ${e instanceof Error ? e.message : String(e)}`);
      }
    });
    return picture;
  }

  /** Runs `step` after the stream's earlier steps, unless it has closed. */
  #step(stream: H264Stream, step: () => void | Promise<void>): void {
    stream.tail = stream.tail.then(async () => {
      if (!stream.closed && !this.#lost) await step();
    });
  }

  #output(stream: H264Stream, frame: F): void {
    const p = this.#pending.get(frame.timestamp);
    if (p === undefined || p.stream !== stream) {
      frame.close();
      return;
    }
    this.#pending.delete(frame.timestamp);
    clearTimeout(p.timer);
    stream.outstanding -= 1;
    // The views sent after this one that are still in the decoder: the frames it took in before
    // giving this one out. Their fewest is the decoder's lag (views that arrive bunched together
    // raise single readings, never the fewest).
    let later = 0;
    for (const [timestamp, q] of this.#pending) {
      if (q.stream === stream && q.sent > 0 && timestamp > frame.timestamp) later += 1;
    }
    stream.lag = Math.min(stream.lag ?? later, later);
    this.#stats.views += 1;
    this.#stats.decode_ms.push(performance.now() - p.sent);
    if (this.#stats.decode_ms.length > 1000) this.#stats.decode_ms.shift();
    if (!p.main) {
      // An auxiliary view's picture is never drawn.
      this.#stats.aux += 1;
      frame.close();
      p.resolve(null);
      return;
    }
    this.#stats.main += 1;
    p.resolve({ frame, rects: p.rects });
  }

  /** The picture is lost: every decoder closes, and `lost` is told once. */
  #lose(reason: string): void {
    if (this.#lost) return;
    this.#lost = true;
    this.close([...this.#open]);
    this.#streams.clear();
    this.#hooks.lost(`h264: ${reason}`);
  }
}
