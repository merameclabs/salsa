// Feedback-channel messages (channel 2): what the client tells the server about
// its own rendering. Client → server only.

import { DecodeError } from './errors.ts';
import { MessageWriter, bool, collect, inRange, positive, readMessage, required, string, uint } from './message.ts';

export const FeedbackMsgType = {
  Presented: 1,
  Received: 2,
  Visibility: 3,
  Lost: 4,
  AudioDelay: 5,
  VideoReceived: 6,
  FollowAlong: 7,
  VideoLate: 8,
} as const;

/** `AudioDelay.ms`'s largest value. */
export const MAX_AUDIO_DELAY_MS = 2000;

/** The client has presented the frame that display `FrameEnd.frame` names (at least 1). */
export interface Presented {
  type: 'Presented';
  frame: number;
}

/**
 * Every message of the display frame that `FrameEnd.frame` names has arrived. Sent as
 * the FrameEnd arrives, or held back to go with that frame's Presented in one message.
 */
export interface Received {
  type: 'Received';
  frame: number;
  /** How long it was held back after the FrameEnd arrived, 1–`MAX_RECEIVED_HELD_MS`: the server
   * takes it off the time it came. */
  held_ms?: number;
}

/** `Received.held_ms`'s largest value: the most a page holds a `Received` back. */
export const MAX_RECEIVED_HELD_MS = 250;

export const VISIBILITY_STATES = ['visible', 'hidden', 'away'] as const;
export type VisibilityState = (typeof VISIBILITY_STATES)[number];

/** The page's visibility: visible, hidden, or away (hidden for its whole grace). */
export interface Visibility {
  type: 'Visibility';
  state: VisibilityState;
}

/** The page lost its picture (a reclaimed video decoder, or a lost WebGL context). */
export interface Lost {
  type: 'Lost';
}

/** How long a sample that reaches the page now waits before the speaker, 0–2,000 ms: the
 * jitter buffer's depth, the context's latency and half the smoothed round trip. */
export interface AudioDelay {
  type: 'AudioDelay';
  ms: number;
}

/** The V access unit that `VideoFrame.frame` names has arrived whole, at `at_us` µs on
 * the page's own clock (`performance.now()`'s): the server's rate control paces the native rung by
 * these arrivals. */
export interface VideoReceived {
  type: 'VideoReceived';
  frame: number;
  at_us: number;
}

/** Follow along: whether this watcher wants the agent slowed to a pace a
 * person can follow. Sent at each change, and after each resume while on. */
export interface FollowAlong {
  type: 'FollowAlong';
  on: boolean;
}

/** `VideoLate.ms`'s largest value. */
export const MAX_VIDEO_LATE_MS = 10_000;

/** The V access unit that `VideoFrame.frame` names was shown `ms` (1–10,000) after it arrived,
 * and so has every one for a while: the decoder, or the page, doesn't keep up with the stream,
 * and the server makes fewer pictures a second for it. */
export interface VideoLate {
  type: 'VideoLate';
  frame: number;
  ms: number;
}

export type FeedbackMessage = Presented | Received | Visibility | Lost | AudioDelay | VideoReceived | FollowAlong | VideoLate;

export function encodeFeedback(m: FeedbackMessage): Uint8Array {
  const w = new MessageWriter(FeedbackMsgType[m.type]);
  switch (m.type) {
    case 'Presented':
      w.uint(1, m.frame);
      break;
    case 'Received':
      w.uint(1, m.frame);
      if (m.held_ms !== undefined) w.uint(2, m.held_ms);
      break;
    case 'Visibility':
      w.string(1, m.state);
      break;
    case 'Lost':
      break;
    case 'AudioDelay':
      w.uint(1, m.ms);
      break;
    case 'VideoReceived':
      w.uint(1, m.frame);
      w.uint(2, m.at_us);
      break;
    case 'FollowAlong':
      w.bool(1, m.on);
      break;
    case 'VideoLate':
      w.uint(1, m.frame);
      w.uint(2, m.ms);
      break;
  }
  return w.finish();
}

function visibilityState(raw: Uint8Array): VisibilityState {
  const s = string(raw);
  const state = VISIBILITY_STATES.find((v) => v === s);
  if (state === undefined) throw new DecodeError('invalid_value');
  return state;
}

export function decodeFeedback(payload: Uint8Array): FeedbackMessage {
  const [msgType, fields] = readMessage(payload);
  switch (msgType) {
    case FeedbackMsgType.Presented: {
      const f = collect(fields, { 1: positive });
      return { type: 'Presented', frame: required(f.get(1) as number | undefined) };
    }
    case FeedbackMsgType.Received: {
      const f = collect(fields, { 1: positive, 2: (raw: Uint8Array) => inRange(uint(raw), 1, MAX_RECEIVED_HELD_MS) });
      const received: Received = { type: 'Received', frame: required(f.get(1) as number | undefined) };
      const held = f.get(2) as number | undefined;
      if (held !== undefined) received.held_ms = held;
      return received;
    }
    case FeedbackMsgType.Visibility: {
      const f = collect(fields, { 1: visibilityState });
      return { type: 'Visibility', state: required(f.get(1) as VisibilityState | undefined) };
    }
    case FeedbackMsgType.Lost:
      collect(fields, {});
      return { type: 'Lost' };
    case FeedbackMsgType.AudioDelay: {
      const f = collect(fields, { 1: (raw: Uint8Array) => inRange(uint(raw), 0, MAX_AUDIO_DELAY_MS) });
      return { type: 'AudioDelay', ms: required(f.get(1) as number | undefined) };
    }
    case FeedbackMsgType.VideoReceived: {
      const f = collect(fields, { 1: positive, 2: uint });
      return {
        type: 'VideoReceived',
        frame: required(f.get(1) as number | undefined),
        at_us: required(f.get(2) as number | undefined),
      };
    }
    case FeedbackMsgType.FollowAlong: {
      const f = collect(fields, { 1: bool });
      return { type: 'FollowAlong', on: required(f.get(1) as boolean | undefined) };
    }
    case FeedbackMsgType.VideoLate: {
      const f = collect(fields, { 1: positive, 2: (raw: Uint8Array) => inRange(uint(raw), 1, MAX_VIDEO_LATE_MS) });
      return { type: 'VideoLate', frame: required(f.get(1) as number | undefined), ms: required(f.get(2) as number | undefined) };
    }
    default:
      throw new DecodeError('unknown_message_type');
  }
}
