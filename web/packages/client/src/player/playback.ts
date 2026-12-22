// The desktop player's logic as pure functions: the seek plan, the display
// records a seek feeds and holds, the records playback hands on, the pointer at a time, and the
// `unsupported` check. desktop-player.ts drives them.
//
// The rule everywhere is `t_us` ≤ T × 1000: a recording's picture at T is the one its
// display stream shows after its newest `FrameEnd` at or before then. The `display` records from a
// `lost` record to the next `Epoch` are skipped, and their `FrameEnd`s don't count.

import { Kind, type RecordEntry } from '../records.ts';
import {
  CODEC_AVC420,
  CODEC_AVC444,
  CODEC_AVC444V2,
  CODEC_BITMAP,
  CODEC_NSCODEC,
  CODEC_REMOTEFX,
  type CursorShape,
  DisplayMsgType,
  decodeCursor,
  decodeDisplay,
} from '../swp/index.ts';

/** A seek to `target_ms` goes on with the current stream when it is ahead of the
 * position and no `Epoch` the summary lists after the stream's first lies in (position, target];
 * otherwise the player asks again with `from_ms`. `start_ms` is the stream's summary's: its first
 * `Epoch` is the first listed at or after it. */
export function seekGoesOn(position_ms: number, target_ms: number, start_ms: number, epochs_ms: number[]): boolean {
  if (target_ms < position_ms) return false;
  const first = epochs_ms.find((e) => e >= start_ms);
  return !epochs_ms.some((e) => (first === undefined || e > first) && e > position_ms && e <= target_ms);
}

/** A display record's message type: its first byte (SWP's types below 64 take one). */
function displayType(r: RecordEntry): number | undefined {
  return r.payload[0];
}

/** What a feed found: the display payloads to hand the worker, in order; how many of the records
 * it consumed (the rest wait); whether it ends inside a lost stretch; and the time of the newest
 * `FrameEnd` it hands over. */
export interface Feed {
  payloads: Uint8Array[];
  taken: number;
  lost: boolean;
  frame_us: number | null;
}

/** The fast-forward to `t_us`: the display records of `records` (in stored order) up to
 * and including the newest counted `FrameEnd` at or before it, skipping lost stretches. Records
 * after that `FrameEnd`, even those at or before `t_us`, wait: feeding them would draw part of a
 * frame the recording never showed whole. `lost`: whether the records before these ended inside
 * a lost stretch. */
export function seekFeed(records: RecordEntry[], t_us: number, lost: boolean): Feed {
  const out: Feed = { payloads: [], taken: 0, lost, frame_us: null };
  let open: Uint8Array[] = [];
  let inLost = lost;
  for (let i = 0; i < records.length; i++) {
    const r = records[i]!;
    if (r.t_us > t_us) break;
    if (r.kind === Kind.lost) {
      inLost = true;
      open = [];
      continue;
    }
    if (r.kind !== Kind.display) continue;
    const type = displayType(r);
    if (inLost && type !== DisplayMsgType.Epoch) continue;
    if (type === DisplayMsgType.Epoch) inLost = false;
    open.push(r.payload);
    if (type === DisplayMsgType.FrameEnd) {
      out.payloads.push(...open);
      open = [];
      out.taken = i + 1;
      out.lost = inLost;
      out.frame_us = r.t_us;
    }
  }
  return out;
}

/** Playback: the records of `records` at or before `t_us` are passed (`taken`), and
 * their display payloads, skipping lost stretches, go to the worker. */
export function playFeed(records: RecordEntry[], t_us: number, lost: boolean): Feed {
  const out: Feed = { payloads: [], taken: 0, lost, frame_us: null };
  for (const r of records) {
    if (r.t_us > t_us) break;
    out.taken += 1;
    if (r.kind === Kind.lost) {
      out.lost = true;
      continue;
    }
    if (r.kind !== Kind.display) continue;
    const type = displayType(r);
    if (out.lost && type !== DisplayMsgType.Epoch) continue;
    if (type === DisplayMsgType.Epoch) out.lost = false;
    if (type === DisplayMsgType.FrameEnd) out.frame_us = r.t_us;
    out.payloads.push(r.payload);
  }
  return out;
}

/** The pointer as the recording holds it: the newest cursor shape, and the newest position. */
export interface PointerState {
  shape: CursorShape | null;
  at: { x: number; y: number } | null;
}

export function noPointer(): PointerState {
  return { shape: null, at: null };
}

/** The state after `r`: a `cursor` record's `CursorShape`, a `pointer` record's
 * `CursorPosition`; anything else (or a record that doesn't decode) changes nothing. */
export function pointerAfter(state: PointerState, r: RecordEntry): PointerState {
  if (r.kind !== Kind.cursor && r.kind !== Kind.pointer) return state;
  let m;
  try {
    m = decodeCursor(r.payload);
  } catch {
    return state;
  }
  if (r.kind === Kind.cursor && m.type === 'CursorShape') return { ...state, shape: m };
  if (r.kind === Kind.pointer && m.type === 'CursorPosition') return { ...state, at: { x: m.x, y: m.y } };
  return state;
}

/** The pointer at `t_us`, the newest `cursor` and `pointer` records at or before it,
 * from `state` (what records before these left). */
export function pointerAt(records: RecordEntry[], t_us: number, state: PointerState = noPointer()): PointerState {
  let s = state;
  for (const r of records) {
    if (r.t_us > t_us) break;
    s = pointerAfter(s, r);
  }
  return s;
}

/** Whether the pointer is drawn: a position has come, and its shape isn't 0 × 0 (no shape yet
 * draws the arrow). */
export function pointerShown(p: PointerState): boolean {
  return p.at !== null && (p.shape === null || (p.shape.width > 0 && p.shape.height > 0));
}

/** What the page can draw (its `desktopMode()` inputs). */
export interface Capabilities {
  webgl2: boolean;
  wasm: boolean;
  h264: boolean;
}

const AVC = new Set<number>([CODEC_AVC420, CODEC_AVC444, CODEC_AVC444V2]);

/** The codecs only `salsa frame` draws: a legacy RDP host's bitmaps and surface bits, and GFX's RemoteFX. */
const FRAMED_ONLY = new Set<number>([CODEC_BITMAP, CODEC_REMOTEFX, CODEC_NSCODEC]);

/** A codec no browser decodes (Legacy RDP hosts; RemoteFX and NSCodec): only the recording's video, made by
 * `salsa replay`, shows what it drew. */
export function framedOnly(payload: Uint8Array): boolean {
  if (payload[0] !== DisplayMsgType.Codec) return false;
  try {
    const m = decodeDisplay(payload);
    return m.type === 'Codec' && FRAMED_ONLY.has(m.codec);
  } catch {
    // The worker finds what doesn't decode.
    return false;
  }
}

/** Whether `payload` is unsupported: a `Layout` on a page without WebGL2 or the WASM codecs, or an avc
 * `Codec` on one without a WebCodecs H.264 decoder. */
export function unsupported(payload: Uint8Array, caps: Capabilities): boolean {
  const type = payload[0];
  if (type === DisplayMsgType.Layout) return !(caps.webgl2 && caps.wasm);
  if (type !== DisplayMsgType.Codec || caps.h264) return false;
  try {
    const m = decodeDisplay(payload);
    return m.type === 'Codec' && AVC.has(m.codec);
  } catch {
    // The worker finds what doesn't decode.
    return false;
  }
}
