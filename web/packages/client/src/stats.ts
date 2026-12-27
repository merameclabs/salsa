// The desktop's counters that the test hook reads (`window.__salsaTest`, Salsa's page's
// test-hook.ts): the desktop view and the display tally keep them.

import type { PassthroughStats, VideoStream } from './display/protocol.ts';
import type { Egress } from './swp/index.ts';
import type { StillReason } from './swp/video.ts';
import type { PageState } from './lifecycle.ts';

export interface DesktopStats {
  epoch: number;
  surface: [number, number] | null;
  /** Presents of either egress. */
  frames: number;
  /** The JPEGs drawn on the rects path: Tight's, a vnc passthrough primary's on a LAN (the
   * server's own JPEG, decoded by the page). */
  jpeg: number;
  cursor: { width: number; height: number; hot_x: number; hot_y: number } | null;
  /** How the picture comes: null before the attachment's first present. */
  egress: Egress | null;
  /** The V stream; null over rects. `configs` counts its `VideoConfig`s, and `keyframes`,
   * `frames` and `refines` its presents. */
  video: (VideoStream & { configs: number; keyframes: number; frames: number; refines: number }) | null;
  /** Passthrough: its frames, the pool's size, the output's size, the payloads by codec,
   * each frame's time from its FrameBegin reaching the display worker to its present over the last
   * 1000, and WebGL's renderer; null off passthrough. Also `displaySeq`, `resumes`
   * (continuing attachments) and `skipped` (fast-forward). */
  passthrough: PassthroughStats | null;
  /** The stills drawn (not in `frames`), by reason, those that failed to decode, and the
   * newest. */
  stills: {
    count: number;
    failed: number;
    reasons: { join: number; behind: number; stills: number; budget: number };
    last: { source: number; width: number; height: number; reason: StillReason } | null;
  };
  /** The `Screen`s drawn (not in `frames`): a desktop's first picture as it is, ahead of its
   * stream's key frame. */
  screens: number;
  /** The page's lifecycle: `visible`, `hidden` or `away`. */
  visibility: PageState;
  /** `Lost` messages sent: a reclaimed decoder, or a lost WebGL context. */
  lost: number;
  /** The display worker's newest `presenting` taken: `on`, and `frames` when it said
   * so. The worker's messages keep their order, so `frames` holds every present it made before
   * it took it, and none after: presents while hidden are `frames` since `on` went false. */
  presentingTaken: { on: boolean; frames: number } | null;
}

/** A key a desktop view sent: exactly one of `keysym` and `scancode` is set. */
export interface DesktopKey {
  keysym: number | null;
  scancode: number | null;
  down: boolean;
  at: number;
}

export interface DesktopPresent {
  frame: number;
  at: number;
  refine: boolean;
}
