// The audio worklet: `salsa-audio`, two output channels. The net worker
// posts it decoded frames and gaps over the port the page hands it; it plays them through the
// adaptive jitter buffer (jitter.ts), measures its output before the page's gain (onsets and the
// frequency), and reports: its stats and onsets to the page, its depth to the net worker. No
// frame passes through the page's main thread. A frame at another rate than 48 kHz (AAC
// passthrough: Windows' 44.1 kHz) is resampled here first, its state carried from frame to frame.
// A recording's replay above 1× begins with its speed: its frames go through a time-stretch
// (stretch.ts) to the buffer.

import { FLOOR_WEBTRANSPORT_MS, JitterBuffer, Meter, RATE } from './jitter.ts';
import type { FromWorklet, ToWorklet, WorkletDepth, WorkletPort } from './protocol.ts';
import { Resampler } from './resample.ts';
import { StretchFeed } from './stretch.ts';

// The AudioWorkletGlobalScope's names, which the DOM library doesn't declare.
declare const AudioWorkletProcessor: { prototype: object; new (): { readonly port: MessagePort } };
declare function registerProcessor(name: string, ctor: new () => object): void;

/** Quanta between two stats to the page (about 250 ms), and two depths to the net worker (about
 * 100 ms). */
const STATS_EVERY = 94;
const DEPTH_EVERY = 38;

class SalsaAudio extends AudioWorkletProcessor {
  #buffer = new JitterBuffer(FLOOR_WEBTRANSPORT_MS);
  #meter = new Meter();
  #net: MessagePort | null = null;
  #resampler: Resampler | null = null;
  #quanta = 0;
  /** A replay above 1×: its frames' time-stretch. */
  #feed: StretchFeed | null = null;
  readonly #push = (samples: Float32Array, seq: number, arrival: number) => this.#buffer.push(samples, seq, arrival);

  constructor() {
    super();
    this.port.onmessage = (e: MessageEvent<WorkletPort>) => {
      if (e.data.type !== 'port') return;
      this.#net?.close();
      this.#net = e.data.port;
      this.#net.onmessage = (m: MessageEvent<ToWorklet>) => this.#fromNet(m.data);
    };
  }

  #fromNet(m: ToWorklet): void {
    switch (m.type) {
      case 'begin':
        this.#buffer.reset(m.floorMs);
        this.#feed = m.speed !== undefined && m.speed > 1 ? new StretchFeed(m.speed) : null;
        this.#resampler = null;
        break;
      case 'end':
        this.#buffer.reset(FLOOR_WEBTRANSPORT_MS);
        this.#feed = null;
        this.#resampler = null;
        break;
      case 'frame': {
        const rate = m.rate ?? RATE;
        let samples = m.samples;
        if (rate !== RATE) {
          if (this.#resampler?.rate !== rate) this.#resampler = new Resampler(rate);
          samples = this.#resampler.process(samples);
        }
        if (this.#feed !== null) this.#feed.frame(m.seq, samples, m.arrival, this.#push);
        else this.#buffer.push(samples, m.seq, m.arrival, m.recovered, ((m.samples.length / 2) * 1000) / rate);
        break;
      }
      case 'gap':
        if (this.#feed !== null) this.#feed.gap(m.seq, this.#push, m.frameMs);
        else this.#buffer.gap(m.frameMs);
        break;
    }
  }

  process(_inputs: Float32Array[][], outputs: Float32Array[][]): boolean {
    const [left, right] = outputs[0] ?? [];
    if (left === undefined || right === undefined) return true;
    this.#buffer.pull(left, right);
    if (this.#meter.measure(left) >= 0) this.port.postMessage({ type: 'onset' } satisfies FromWorklet);
    this.#quanta += 1;
    if (this.#quanta % DEPTH_EVERY === 0) {
      const depth: WorkletDepth = { type: 'depth', ms: this.#buffer.depthMs, playing: this.#buffer.playing };
      this.#net?.postMessage(depth);
    }
    if (this.#quanta % STATS_EVERY === 0) {
      const b = this.#buffer;
      this.port.postMessage({
        type: 'stats',
        stats: {
          played_ms: Math.round((b.played * 1000) / RATE),
          underruns: b.underruns,
          trimmed_ms: b.trimmedMs,
          depth_ms: Math.round(b.depthMs),
          target_ms: Math.round(b.targetMs),
          freq_hz: Math.round(this.#meter.freqHz * 10) / 10,
          peak: Math.round(this.#meter.peak * 1000) / 1000,
        },
      } satisfies FromWorklet);
    }
    return true;
  }
}

registerProcessor('salsa-audio', SalsaAudio);
