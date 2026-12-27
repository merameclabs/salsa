// The live view's picture: one 2D canvas the desktop's size. V is
// decoded by a `VideoDecoder` on this thread, under the video rules (`VideoRules`), each
// frame drawn and closed; a still is decoded with `createImageBitmap` and drawn over the whole
// surface. A frame that fails to decode ends the view. No worker, no WebAssembly.

import { colorSpaceOf, VideoError, VideoRules, probeAcceleration } from '@salsa/client/internal/display/video.ts';
import type { DrawGeometry, StillGeometry } from '@salsa/client/internal/display/video.ts';
import type { Still, VideoColor, VideoMessage } from '@salsa/client/internal/swp/video.ts';

/** What the picture counts, for the test hook. */
export interface PictureStats {
  frames: number;
  keyframes: number;
  stills: number;
  /** Frames and stills drawn. */
  pictures: number;
  /** From `start` to the first picture drawn. */
  first_picture_ms: number | null;
}

export interface PictureOptions {
  canvas: HTMLCanvasElement;
  /** A stills attachment takes stills alone. */
  stills: boolean;
  /** When the tool result arrived: `first_picture_ms` counts from it. */
  start: number;
  now(): number;
  /** The picture can't go on: the view shows it and ends. */
  failed(message: string): void;
  /** Each picture drawn. */
  drawn?(): void;
}

export const DECODE_FAILED = "this browser can't decode the live view";

export class Picture {
  readonly #o: PictureOptions;
  readonly #context: CanvasRenderingContext2D | null;
  readonly #rules = new VideoRules();
  #decoder: VideoDecoder | null = null;
  #geometry: DrawGeometry | null = null;
  /** Messages that came while a decoder was being configured. */
  #waiting: VideoMessage[] | null = null;
  #generation = 0;
  #stillsCome = 0;
  #broken = false;
  readonly stats: PictureStats = { frames: 0, keyframes: 0, stills: 0, pictures: 0, first_picture_ms: null };

  constructor(o: PictureOptions) {
    this.#o = o;
    this.#context = o.canvas.getContext('2d');
    this.#rules.begin(o.stills);
  }

  /** One message on channel 17. */
  video(m: VideoMessage): void {
    if (this.#broken) return;
    if (this.#waiting !== null) {
      this.#waiting.push(m);
      return;
    }
    let step;
    try {
      step = this.#rules.apply(m);
    } catch (e) {
      if (!(e instanceof VideoError)) throw e;
      this.#fail(e.message);
      return;
    }
    if (step.type === 'drop') return;
    if (step.type === 'still') {
      // A still ends the stream: the decoder goes, and the canvas keeps the still until the next
      // VideoConfig's first frame.
      this.#closeDecoder();
      void this.#still(step.still, step.geometry);
      return;
    }
    if (step.type === 'config') {
      void this.#configure(step.config.codec, step.geometry, step.config.color);
      return;
    }
    // A live view's connection never says `Hello.exact`, and it opens nothing (a `Screen` is an
    // opener's): none comes, and one that did is not drawn.
    if (step.type === 'exact' || step.type === 'screen') return;
    const decoder = this.#decoder;
    if (decoder === null || decoder.state !== 'configured') {
      this.#fail('a frame with no decoder configured');
      return;
    }
    if (step.key) this.stats.keyframes += 1;
    try {
      decoder.decode(new EncodedVideoChunk({ type: step.key ? 'key' : 'delta', timestamp: step.frame * 1000, data: step.data }));
    } catch {
      this.#fail(DECODE_FAILED);
    }
  }

  /** The view went away: the decoder and what it holds go. */
  close(): void {
    this.#broken = true;
    this.#closeDecoder();
  }

  async #configure(codec: string, g: DrawGeometry, color: VideoColor | undefined): Promise<void> {
    this.#closeDecoder();
    const mine = this.#generation;
    this.#waiting = [];
    const base = { codec, codedWidth: g.codedWidth, codedHeight: g.codedHeight, optimizeForLatency: true };
    const acceleration = await probeAcceleration((c) => VideoDecoder.isConfigSupported(c), base);
    if (mine !== this.#generation || this.#broken) return;
    if (acceleration === null) {
      this.#fail(DECODE_FAILED);
      return;
    }
    const decoder = new VideoDecoder({
      output: (frame) => this.#draw(frame, mine),
      error: () => {
        if (mine === this.#generation) this.#fail(DECODE_FAILED);
      },
    });
    decoder.configure({ ...base, hardwareAcceleration: acceleration, colorSpace: colorSpaceOf(color) });
    this.#decoder = decoder;
    this.#geometry = g;
    const queued = this.#waiting;
    this.#waiting = null;
    for (const m of queued) {
      if (this.#broken) return;
      this.video(m);
    }
  }

  #draw(frame: VideoFrame, mine: number): void {
    const g = this.#geometry;
    if (mine !== this.#generation || g === null || this.#context === null) {
      frame.close();
      return;
    }
    this.#size(g.width, g.height);
    this.#context.drawImage(frame, 0, 0, g.pictureWidth, g.pictureHeight, 0, 0, g.width, g.height);
    frame.close();
    this.stats.frames += 1;
    this.#pictured();
  }

  /** A still, unless something newer was drawn or came while it decoded. */
  async #still(still: Still, g: StillGeometry): Promise<void> {
    const mine = ++this.#stillsCome;
    const frames = this.stats.frames;
    let bitmap: ImageBitmap;
    try {
      bitmap = await createImageBitmap(new Blob([still.data as Uint8Array<ArrayBuffer>], { type: 'image/jpeg' }));
    } catch {
      this.#fail(DECODE_FAILED);
      return;
    }
    if (mine !== this.#stillsCome || frames !== this.stats.frames || this.#broken || this.#context === null) {
      bitmap.close();
      return;
    }
    this.#size(g.width, g.height);
    this.#context.drawImage(bitmap, 0, 0, g.imageWidth, g.imageHeight, 0, 0, g.width, g.height);
    bitmap.close();
    this.stats.stills += 1;
    this.#pictured();
  }

  #size(width: number, height: number): void {
    const canvas = this.#o.canvas;
    if (canvas.width !== width || canvas.height !== height) {
      canvas.width = width;
      canvas.height = height;
    }
  }

  #pictured(): void {
    this.stats.pictures += 1;
    if (this.stats.first_picture_ms === null) {
      this.stats.first_picture_ms = Math.max(0, Math.round(this.#o.now() - this.#o.start));
    }
    this.#o.drawn?.();
  }

  #closeDecoder(): void {
    this.#generation += 1;
    this.#waiting = null;
    const decoder = this.#decoder;
    this.#decoder = null;
    if (decoder !== null && decoder.state !== 'closed') {
      try {
        decoder.close();
      } catch {
        // Already closed.
      }
    }
  }

  #fail(message: string): void {
    if (this.#broken) return;
    this.#broken = true;
    this.#closeDecoder();
    this.#o.failed(message.startsWith('rule') ? DECODE_FAILED : message);
  }
}
