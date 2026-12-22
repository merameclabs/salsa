// Messages between the net worker, the audio worklet and the page.

/** Net worker → worklet, over the port the page hands both. */
export type ToWorklet =
  /** An attachment begins: everything starts again, with the transport's floor. A recording's
   * replay above 1× gives its `speed`: the frames are time-stretched to it (stretch.ts). */
  | { type: 'begin'; floorMs: number; speed?: number }
  /** A decoded frame: planar stereo, the left channel's 960 samples then the right's; `arrival` when the net worker
   * received it (its clock, ms); `recovered` when it was rebuilt from `red`. An AAC frame (AAC passthrough) is 1,024
   * samples a channel at `rate` (Windows' 44,100 Hz), which the worklet resamples to 48 kHz; without `rate`, 48 kHz. */
  | { type: 'frame'; seq: number; samples: Float32Array; arrival: number; recovered: boolean; rate?: number }
  /** A lost frame: `frameMs` (else 20 ms) of silence. */
  | { type: 'gap'; seq: number; frameMs?: number }
  /** The attachment ended: the buffer empties. */
  | { type: 'end' };

/** Worklet → net worker: the buffer's depth, for the delay report, while it plays. */
export interface WorkletDepth {
  type: 'depth';
  ms: number;
  playing: boolean;
}

/** Page → worklet, over its node's port: the net worker's port. */
export interface WorkletPort {
  type: 'port';
  port: MessagePort;
}

/** What the worklet measures, for the test hook. */
export interface WorkletStats {
  played_ms: number;
  underruns: number;
  trimmed_ms: number;
  depth_ms: number;
  target_ms: number;
  freq_hz: number;
  peak: number;
}

/** Worklet → page, over its node's port. */
export type FromWorklet = { type: 'stats'; stats: WorkletStats } | { type: 'onset' };

/** What the net worker counts, for the page: since the attachment began. */
export interface NetAudioStats {
  /** Channel-7 messages received, those by datagram, and their bytes (whole, header included). */
  frames: number;
  /** Of `frames`, the `AacFrame`s (AAC passthrough). */
  aac: number;
  datagrams: number;
  bytes: number;
  decoded: number;
  recovered: number;
  lost: number;
  late: number;
  /** The last `AudioDelay` sent; null before one. */
  delay_ms: number | null;
}

/** The counts before an attachment's first frame. */
export function blankNetAudioStats(): NetAudioStats {
  return { frames: 0, aac: 0, datagrams: 0, bytes: 0, decoded: 0, recovered: 0, lost: 0, late: 0, delay_ms: null };
}
