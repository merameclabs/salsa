// The net worker's sound: channel 7's frames, from datagrams or the main
// stream, through the loss rules (receive.ts) and WebCodecs' `AudioDecoder`, to the worklet over
// the port the page hands it. A dedicated worker has WebCodecs; the main thread never handles a
// frame. The page's playout delay goes back to the gateway as `AudioDelay`: the
// worklet's depth, the context's latency (the page's) and half the smoothed round trip.
//
// AAC passthrough: an `AacFrame` (one AAC-LC access unit from a Windows host) decodes with a decoder
// configured from its `config` (the AudioSpecificConfig: `mp4a.40.2` at its rate and channels), and
// goes to the worklet at its own rate, which the worklet resamples to 48 kHz. Its
// losses are found as an `OpusFrame`'s are, with no `red`. A frame of the other codec, or of another
// config, closes the decoder and makes a new one: what the old one held plays as gaps.

import type { AudioMessage } from '../swp/index.ts';
import { FLOOR_WEBTRANSPORT_MS, FLOOR_WSS_MS } from './jitter.ts';
import { blankNetAudioStats, type NetAudioStats, type ToWorklet, type WorkletDepth } from './protocol.ts';
import { DelayReport, Receiver } from './receive.ts';

/** What WebCodecs decodes: Opus at 48 kHz, two channels, with no description. */
export const OPUS_CONFIG = { codec: 'opus', sampleRate: 48_000, numberOfChannels: 2 } as const;

/** Samples a channel in one AAC-LC frame. */
export const AAC_FRAME_SAMPLES = 1024;

/** AAC-LC's rates up to 48 kHz, by the AudioSpecificConfig's index (ISO/IEC 14496-3 1.6.3.4): 0 for the
 * three above it. */
const AAC_RATES = [0, 0, 0, 48e3, 44100, 32e3, 24e3, 22050, 16e3, 12e3, 11025, 8e3];

/** The `AudioDecoder` config of an AAC-LC stream from its AudioSpecificConfig, or null for one this pipe doesn't
 * play: an object type other than AAC-LC (2), a rate above 48 kHz or one without an index, or other than 1 or
 * 2 channels. */
export function aacConfig(asc: Uint8Array): AudioDecoderConfig | null {
  const sampleRate = AAC_RATES[((asc[0]! & 7) << 1) | (asc[1]! >> 7)];
  const numberOfChannels = (asc[1]! >> 3) & 15;
  return asc.length > 1 && asc[0]! >> 3 === 2 && sampleRate && (numberOfChannels === 1 || numberOfChannels === 2)
    ? { codec: 'mp4a.40.2', sampleRate, numberOfChannels, description: asc.slice() }
    : null;
}

/** The config a page asks WebCodecs about before it asks for AAC: Windows' 44.1 kHz stereo. */
export const AAC_PROBE_CONFIG: AudioDecoderConfig = aacConfig(Uint8Array.of(0x12, 0x10))!;

/** The counts go to the page at most this often, and at an attachment's first frame. */
const STATS_EVERY_MS = 200;

/** What waits for the decoder's output, in order: a frame being decoded, or a gap behind one. */
type Pending =
  | { kind: 'frame'; seq: number; arrival: number; recovered: boolean }
  | { kind: 'gap'; seq: number; frameMs?: number };

/** The decoder's stream: `opus`, or an AAC stream's config in hex; the decoder's config, null for an AAC
 * stream this pipe doesn't play (each of its frames plays as a gap); and an AAC frame's length. */
interface Stream {
  key: string;
  config: AudioDecoderConfig | null;
  /** An AAC frame's length in ms; undefined for Opus's 20. */
  frameMs?: number;
}

/** An AAC frame's length at `rate`, in ms. */
const aacFrameMs = (rate: number): number => (AAC_FRAME_SAMPLES * 1000) / rate;

const OPUS_STREAM: Stream = { key: 'opus', config: OPUS_CONFIG };

/** What the pipe tells its owner. */
export interface PipeEvents {
  /** Send `AudioDelay{ms}` on channel 2. */
  delay(ms: number): void;
  /** The counts changed; `first` at an attachment's first frame. */
  stats(stats: NetAudioStats, first: boolean): void;
}

export class AudioPipe {
  readonly #events: PipeEvents;
  #port: MessagePort | null = null;
  #decoder: AudioDecoder | null = null;
  /** The stream the decoder decodes. */
  #stream: Stream = OPUS_STREAM;
  #pending: Pending[] = [];
  readonly #receiver = new Receiver();
  #report = new DelayReport();
  #stats: NetAudioStats = blankNetAudioStats();
  /** An attachment is open: frames are taken. */
  #open = false;
  /** The context's output latency, from the page; the connection's smoothed round trip. */
  #latencyMs = 0;
  #srttMs = 0;
  #statsAt = Number.NEGATIVE_INFINITY;

  constructor(events: PipeEvents) {
    this.#events = events;
  }

  /** The port to the worklet. */
  port(port: MessagePort): void {
    this.#port?.close();
    this.#port = port;
    port.onmessage = (e: MessageEvent<WorkletDepth>) => {
      if (e.data.type === 'depth') this.#depth(e.data);
    };
  }

  latency(ms: number): void {
    this.#latencyMs = ms;
  }

  srtt(ms: number): void {
    this.#srttMs = ms;
  }

  /** A desktop attachment begins, over `transport`: everything starts again. */
  begin(transport: 'wss' | 'webtransport' | null): void {
    this.end();
    this.#open = true;
    this.#receiver.begin();
    this.#report.begin();
    this.#stats = blankNetAudioStats();
    this.#post({ type: 'begin', floorMs: transport === 'webtransport' ? FLOOR_WEBTRANSPORT_MS : FLOOR_WSS_MS });
  }

  /** The attachment ended: the decoder is closed, and the state cleared. */
  end(): void {
    if (!this.#open) return;
    this.#open = false;
    try {
      this.#decoder?.close();
    } catch {
      // Already closed.
    }
    this.#decoder = null;
    this.#stream = OPUS_STREAM;
    this.#pending = [];
    this.#post({ type: 'end' });
  }

  /** One `OpusFrame` or `AacFrame`, as a datagram of `bytes` or on the stream (`bytes` its whole frame). */
  frame(frame: AudioMessage, datagram: boolean, bytes: number): void {
    if (!this.#open) return;
    const arrival = performance.now();
    const first = this.#stats.frames === 0;
    this.#stats.frames += 1;
    if (datagram) this.#stats.datagrams += 1;
    this.#stats.bytes += bytes;
    let stream = OPUS_STREAM;
    if (frame.type === 'AacFrame') {
      this.#stats.aac += 1;
      const key = Array.from(frame.config, (b) => b.toString(16).padStart(2, '0')).join('');
      if (this.#stream.key === key) stream = this.#stream;
      else {
        const config = aacConfig(frame.config);
        // A stream this page can't play is lost, as a frame that won't decode is: Windows' rate's silence.
        stream = { key, config, frameMs: aacFrameMs(config?.sampleRate ?? 44_100) };
      }
    }
    if (stream.key !== this.#stream.key) this.#switch(stream);
    const packet = frame.type === 'AacFrame' ? frame.aac : frame.opus;
    const red = frame.type === 'OpusFrame' ? frame.red : undefined;
    for (const item of this.#receiver.receive(frame.seq, packet, red)) {
      if (item.kind === 'gap') {
        this.#gap(item.seq);
        continue;
      }
      this.#decode(item.seq, item.packet, arrival, item.recovered);
    }
    this.#counts(first);
  }

  /** A lost frame of the stream: to the worklet now, or behind the frames being decoded. */
  #gap(seq: number): void {
    if (this.#pending.length === 0) this.#post({ type: 'gap', seq, ...gapMs(this.#stream) });
    else this.#pending.push({ kind: 'gap', seq, ...gapMs(this.#stream) });
  }

  /** Another codec or config: the decoder closes, what it held plays as gaps, and the next frame makes one. */
  #switch(stream: Stream): void {
    this.#failed();
    this.#stream = stream;
  }

  #decode(seq: number, packet: Uint8Array, arrival: number, recovered: boolean): void {
    if (this.#stream.config === null) {
      // An AAC stream this page can't decode: each frame plays as its length of silence.
      this.#gap(seq);
      return;
    }
    const decoder = this.#decoder ?? this.#makeDecoder();
    if (decoder === null) return;
    this.#pending.push({ kind: 'frame', seq, arrival, recovered });
    const duration = (this.#stream.frameMs ?? 20) * 1000;
    try {
      decoder.decode(new EncodedAudioChunk({ type: 'key', timestamp: Math.round(seq * duration), data: packet }));
    } catch {
      this.#failed();
    }
  }

  #makeDecoder(): AudioDecoder | null {
    if (typeof AudioDecoder !== 'function') return null;
    const decoder = new AudioDecoder({
      output: (data) => this.#output(decoder, data),
      error: () => {
        if (this.#decoder === decoder) this.#failed();
      },
    });
    const config = this.#stream.config;
    if (config === null) return null;
    try {
      decoder.configure(config);
    } catch {
      return null;
    }
    this.#decoder = decoder;
    return decoder;
  }

  /** A decoded frame: planar, to the worklet, after the gaps that wait for it. */
  #output(decoder: AudioDecoder, data: AudioData): void {
    try {
      if (decoder !== this.#decoder) return;
      let head = this.#pending.shift();
      while (head?.kind === 'gap') {
        this.#post({ type: 'gap', seq: head.seq, ...gapMs(head) });
        head = this.#pending.shift();
      }
      if (head === undefined) return;
      const samples = planarStereo(data);
      this.#stats.decoded += 1;
      // AAC's rate is the host's: the worklet resamples it.
      const rate = data.sampleRate === 48_000 ? {} : { rate: data.sampleRate };
      this.#post({ type: 'frame', seq: head.seq, samples, arrival: head.arrival, recovered: head.recovered, ...rate }, [
        samples.buffer,
      ]);
      // Gaps behind the last frame being decoded go now.
      for (let gap = this.#pending[0]; gap?.kind === 'gap'; gap = this.#pending[0]) {
        this.#pending.shift();
        this.#post({ type: 'gap', seq: gap.seq, ...gapMs(gap) });
      }
    } finally {
      data.close();
    }
  }

  /** The decoder failed: what it held plays as gaps, and the next frame makes a new one. */
  #failed(): void {
    const decoder = this.#decoder;
    this.#decoder = null;
    try {
      decoder?.close();
    } catch {
      // Already closed.
    }
    for (const p of this.#pending) this.#post({ type: 'gap', seq: p.seq, ...gapMs(this.#stream) });
    this.#pending = [];
  }

  /** The worklet's depth: the delay, as `AudioDelay` sends it, once it plays. */
  #depth(d: WorkletDepth): void {
    if (!this.#open || !d.playing || this.#stats.frames === 0) return;
    const ms = this.#report.update(d.ms + this.#latencyMs + this.#srttMs / 2, performance.now());
    if (ms === null) return;
    this.#stats.delay_ms = ms;
    this.#events.delay(ms);
    this.#counts(false);
  }

  #counts(first: boolean): void {
    const now = performance.now();
    const r = this.#receiver;
    this.#stats = { ...this.#stats, recovered: r.recovered, lost: r.lost, late: r.late };
    if (!first && now - this.#statsAt < STATS_EVERY_MS) return;
    this.#statsAt = now;
    this.#events.stats({ ...this.#stats }, first);
  }

  #post(message: ToWorklet, transfer: Transferable[] = []): void {
    this.#port?.postMessage(message, transfer);
  }
}

/** A gap's length for the worklet, a stream's or a pending gap's: nothing for Opus's 20 ms. */
function gapMs({ frameMs }: { frameMs?: number }): { frameMs?: number } {
  return frameMs === undefined ? {} : { frameMs };
}

/** A decoded frame's samples, planar stereo (left, then right): a mono frame plays on both
 * channels. */
export function planarStereo(data: AudioData): Float32Array {
  const n = data.numberOfFrames;
  const samples = new Float32Array(2 * n);
  data.copyTo(samples.subarray(0, n), { planeIndex: 0, format: 'f32-planar' });
  if (data.numberOfChannels === 2) data.copyTo(samples.subarray(n), { planeIndex: 1, format: 'f32-planar' });
  else samples.copyWithin(n, 0, n);
  return samples;
}
