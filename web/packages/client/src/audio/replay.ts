// The desktop player's sound: a recording's `audio` records, decoded on the
// page with WebCodecs' `AudioDecoder` ahead of the position, and handed to the page's `salsa-audio`
// worklet as the position passes them, while playing at up to 8× (`SOUND_SPEED_MAX`).
//
// - `begin` (floor 40 ms; 120 above 1×) when playing starts at such a speed; each frame, with its record's `seq`,
//   as the position passes its time; `end` at a pause, a seek, another speed, or the end.
// - Above 1× the `begin` carries the speed, and the
//   worklet time-stretches the frames to it, their pitch kept (stretch.ts); each frame's arrival is
//   the clock time the position passed it at that speed. Above 8× nothing plays, and the view says
//   `fast`.
// - A frame whose decode hasn't come back when the position passes it goes when it does, in
//   order; a frame that won't decode plays as a gap.
// - A page without `AudioDecoder`, or without the worklet, plays the picture alone (`none`).
// - AAC passthrough: an `AacFrame` record decodes with its config (`aacConfig`), and goes to the
//   worklet at its rate, which the worklet resamples to 48 kHz. A record of another codec or config
//   than the one before makes a new decoder; what the old one held plays as gaps (of 20 ms).

import { decodeAudio } from '../swp/index.ts';
import type { RecordEntry } from '../records.ts';
import { OPUS_CONFIG, aacConfig, planarStereo } from './pipe.ts';
import type { ToWorklet } from './protocol.ts';

/** The worklet's floor while a recording plays: it comes from the page, not over a network. */
export const REPLAY_FLOOR_MS = 40;
/** Its floor above 1×: the position moves in bursts of up to 8 × a frame, and stands still for a
 * frame or more when the display or the read falls behind, and the frames are sent only as it
 * passes them (their arrivals are the times it should have, so the buffer learns no jitter from
 * it). 120 ms holds those stalls, and keeps the sound within about 110 ms of the picture. */
export const REPLAY_FAST_FLOOR_MS = 120;
/** Audio records are decoded this far ahead of the position, at 1× (at a speed, that times it). */
export const DECODE_AHEAD_US = 200_000;
/** The speeds the replay plays sound at; above, it is silent and says so. */
export const SOUND_SPEED_MAX = 8;

/** One frame on its way to the worklet, in record order. */
interface Entry {
  record: RecordEntry;
  seq: number;
  /** The decoded frame (planar stereo) at `rate`, `null` while decoding, `'gap'` when it won't decode. */
  samples: Float32Array | null | 'gap';
  /** The position has passed it: when it has, the clock time it did. */
  arrival: number | null;
  /** A decoded AAC frame's rate; undefined for 48 kHz. */
  rate?: number;
}

export interface ReplaySoundView {
  /** `fast` at a speed above `SOUND_SPEED_MAX`, which plays no sound. */
  state: 'none' | 'idle' | 'playing' | 'fast';
  /** Frames given to the worklet. */
  frames: number;
}

export class ReplaySound {
  #port: MessagePort | null = null;
  #decoder: AudioDecoder | null = null;
  /** The decoder's stream: `opus`, or an AAC config's bytes. */
  #stream = 'opus';
  #entries: Entry[] = [];
  /** The records being decoded or decoded, so each goes once. */
  #taken = new WeakSet<RecordEntry>();
  #playing = false;
  #frames = 0;
  /** The speed set, and the one it plays at while playing. */
  #speed = 1;
  #playingAt = 1;

  /** The port to the worklet, once the page has made it. */
  port(port: MessagePort): void {
    this.#port?.close();
    this.#port = port;
  }

  get ready(): boolean {
    return this.#port !== null && typeof AudioDecoder === 'function';
  }

  get playing(): boolean {
    return this.#playing;
  }

  view(): ReplaySoundView {
    const state = !this.ready ? 'none' : this.#speed > SOUND_SPEED_MAX ? 'fast' : this.#playing ? 'playing' : 'idle';
    return { state, frames: this.#frames };
  }

  /** The speed playing is at, or will be. */
  set speed(speed: number) {
    this.#speed = speed;
  }

  /** Playing starts at `speed`, up to `SOUND_SPEED_MAX`: the worklet starts again. */
  begin(speed: number): void {
    if (!this.ready || speed > SOUND_SPEED_MAX) return;
    if (this.#playing && this.#playingAt === speed) return;
    this.end();
    this.#speed = speed;
    this.#playingAt = speed;
    this.#playing = true;
    this.#post({ type: 'begin', floorMs: speed === 1 ? REPLAY_FLOOR_MS : REPLAY_FAST_FLOOR_MS, speed });
  }

  /** It stops (a pause, a seek, another speed, the end): the worklet empties, and what was being
   * decoded is dropped. */
  end(): void {
    if (!this.#playing) return;
    this.#playing = false;
    this.#post({ type: 'end' });
    try {
      this.#decoder?.close();
    } catch {
      // Already closed.
    }
    this.#decoder = null;
    this.#entries = [];
    this.#taken = new WeakSet();
  }

  /** An `audio` record the position will pass soon: decoded now, while playing. */
  ahead(record: RecordEntry): void {
    if (!this.#playing || this.#taken.has(record)) return;
    this.#taken.add(record);
    let m;
    try {
      m = decodeAudio(record.payload);
    } catch {
      // Not an audio message: nothing plays for it.
      return;
    }
    const [stream, config, data] =
      m.type === 'AacFrame' ? [String(m.config), aacConfig(m.config), m.aac] : ['opus', OPUS_CONFIG, m.opus];
    if (stream !== this.#stream) {
      this.#failed();
      this.#stream = stream;
    }
    const entry: Entry = { record, seq: m.seq, samples: null, arrival: null };
    this.#entries.push(entry);
    const decoder = config && (this.#decoder ?? this.#makeDecoder(config));
    if (!decoder) {
      entry.samples = 'gap';
      return;
    }
    try {
      decoder.decode(new EncodedAudioChunk({ type: 'key', timestamp: m.seq * 20_000, data }));
    } catch {
      this.#failed();
    }
  }

  /** The position passed an `audio` record, at clock time `arrival`: its frame goes to the
   * worklet once decoded. */
  passed(record: RecordEntry, arrival: number): void {
    if (!this.#playing) return;
    this.ahead(record);
    const entry = this.#entries.find((e) => e.record === record);
    if (entry === undefined) return;
    entry.arrival = arrival;
    this.#flush();
  }

  #makeDecoder(config: AudioDecoderConfig): AudioDecoder | null {
    if (typeof AudioDecoder !== 'function') return null;
    try {
      const decoder = new AudioDecoder({
        output: (data) => this.#output(decoder, data),
        error: () => {
          if (this.#decoder === decoder) this.#failed();
        },
      });
      decoder.configure(config);
      this.#decoder = decoder;
      return decoder;
    } catch {
      return null;
    }
  }

  /** A decoded frame: the oldest entry still decoding. */
  #output(decoder: AudioDecoder, data: AudioData): void {
    try {
      if (decoder !== this.#decoder) return;
      const entry = this.#entries.find((e) => e.samples === null);
      if (entry === undefined) return;
      entry.samples = planarStereo(data);
      // AAC's rate is the host's: the worklet resamples it.
      if (data.sampleRate !== 48_000) entry.rate = data.sampleRate;
    } finally {
      data.close();
    }
    this.#flush();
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
    for (const e of this.#entries) if (e.samples === null) e.samples = 'gap';
    this.#flush();
  }

  /** The passed frames, in order, as far as the first still decoding. */
  #flush(): void {
    for (;;) {
      const head = this.#entries[0];
      if (head === undefined || head.arrival === null || head.samples === null) return;
      this.#entries.shift();
      if (head.samples === 'gap') {
        this.#post({ type: 'gap', seq: head.seq });
      } else {
        this.#frames += 1;
        const rate = head.rate === undefined ? {} : { rate: head.rate };
        this.#post({ type: 'frame', seq: head.seq, samples: head.samples, arrival: head.arrival, recovered: false, ...rate }, [
          head.samples.buffer,
        ]);
      }
    }
  }

  #post(message: ToWorklet, transfer: Transferable[] = []): void {
    this.#port?.postMessage(message, transfer);
  }
}
