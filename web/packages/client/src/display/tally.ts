// What the display worker reports of an attachment, counted for `desktopStats()`: the
// live desktop's and the desktop player's alike.

import type { VideoStream } from './protocol.ts';
import type { Egress, StillReason } from '../swp/index.ts';
import type { DesktopStats } from '../stats.ts';

export type TalliedStats = Pick<DesktopStats, 'epoch' | 'frames' | 'egress' | 'video' | 'passthrough' | 'stills' | 'jpeg' | 'screens'>;

export class DisplayTally {
  epoch = 0;
  frames = 0;
  /** The JPEGs the rects path decoded (Tight's). */
  jpeg = 0;
  /** The `Screen`s drawn: they aren't frames. */
  screens = 0;
  /** How the attachment's picture comes, once it has presented. */
  egress: Egress | null = null;
  #video: DesktopStats['video'] = null;
  #passthrough: DesktopStats['passthrough'] = null;
  /** The stills drawn, those that didn't decode, and the newest. */
  #stills: DesktopStats['stills'] = { count: 0, failed: 0, reasons: { join: 0, behind: 0, stills: 0, budget: 0 }, last: null };
  /** Whether the newest present was a still: its reason, else null. */
  lastStill: StillReason | null = null;

  /** A new attachment: the epoch counts again from its first, and its egress is known at its
   * first present. */
  begin(): void {
    this.epoch = 0;
    this.egress = null;
  }

  /** Over rects and passthrough there is no V stream; off passthrough there are no passthrough
   * stats. */
  setEgress(egress: Egress): void {
    this.egress = egress;
    if (egress !== 'v') this.#video = null;
    if (egress !== 'passthrough') this.#passthrough = null;
  }

  /** A passthrough present's stats. */
  passthrough(stats: DesktopStats['passthrough']): void {
    if (this.egress === 'passthrough') this.#passthrough = stats;
  }

  /** A V stream's decoder is configured. */
  video(stream: VideoStream): void {
    const v = this.#video;
    this.#video = { ...stream, configs: (v?.configs ?? 0) + 1, keyframes: v?.keyframes ?? 0, frames: v?.frames ?? 0, refines: v?.refines ?? 0 };
  }

  /** An `Epoch` on channel 16. The display worker closes any V stream's decoder there, so the V
   * stream is over even when none of its frames was presented, as when a primary returns to
   * passthrough right after V's key frame. */
  setEpoch(epoch: number): void {
    this.epoch = epoch;
    this.#video = null;
  }

  /** A still went onto the canvas: it isn't a frame. */
  still(source: number, reason: StillReason, width: number, height: number): void {
    const s = this.#stills;
    s.count += 1;
    s.reasons[reason] += 1;
    s.last = { source, width, height, reason };
    this.lastStill = reason;
  }

  /** A still that didn't decode as an image, dropped. */
  stillFailed(): void {
    this.#stills.failed += 1;
  }

  /** A frame went onto a canvas. `refine` and `key` are a V frame's flags. */
  present(refine: boolean, key: boolean): void {
    this.lastStill = null;
    this.frames += 1;
    const v = this.#video;
    if (v !== null && this.egress === 'v') {
      v.frames += 1;
      if (key) v.keyframes += 1;
      if (refine) v.refines += 1;
    }
  }

  stats(): TalliedStats {
    return {
      epoch: this.epoch,
      frames: this.frames,
      jpeg: this.jpeg,
      screens: this.screens,
      egress: this.egress,
      video: this.#video === null ? null : { ...this.#video },
      passthrough: this.#passthrough === null ? null : { ...this.#passthrough },
      stills: {
        ...this.#stills,
        reasons: { ...this.#stills.reasons },
        last: this.#stills.last === null ? null : { ...this.#stills.last },
      },
    };
  }
}
