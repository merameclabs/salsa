// Display-channel messages (`display/0`, channel 16): the protocol-neutral display model
// a desktop session's adapter translates its source protocol into. Server → client only. The codec
// checks each field's range; the display rules (crates/salsa-proto/README.md §6b) are the
// receiver's: web/packages/client/src/display/model.ts.

import { DecodeError } from './errors.ts';
import { MessageWriter, bytes, collect, inRange, nonEmptyBytes, positive, readMessage, required, string, uint, uints } from './message.ts';

export const DisplayMsgType = {
  Epoch: 1,
  CreateSurface: 2,
  Codec: 3,
  SurfaceToSurface: 4,
  FrameBegin: 5,
  FrameEnd: 6,
  Layout: 7,
  DeleteSurface: 8,
  MapSurfaceToOutput: 9,
  SolidFill: 10,
  SurfaceToCache: 11,
  CacheToSurface: 12,
  EvictCache: 13,
  Packed: 14,
  CodecPart: 15,
} as const;

/** `Codec.codec` 1: one zstd frame of the rect's pixels, rows top to bottom, each R, G, B, A. */
export const CODEC_ZSTD_RAW = 1;
/** `Codec.codec` 2: width × height × 4 bytes, each B, G, R and an ignored byte. */
export const CODEC_UNCOMPRESSED = 2;
/** `Codec.codec` 3: one RDP 6.0 bitmap stream, as GFX's Planar carries it. */
export const CODEC_PLANAR = 3;
/** `Codec.codec` 4: one ClearCodec bitmap stream for the rect, as GFX carries it. */
export const CODEC_CLEARCODEC = 4;
/** `Codec.codec` 5: one RemoteFX Progressive bitmap stream; its rect is its whole surface. */
export const CODEC_PROGRESSIVE = 5;
/** `Codec.codec` 6: one Alpha bitmap stream. It carries opacity only: no pixel changes. */
export const CODEC_ALPHA = 6;
/** `Codec.codec` 7: one AVC420 bitmap stream (MS-RDPEGFX 2.2.4.4), with the gateway's SPS. */
export const CODEC_AVC420 = 7;
/** `Codec.codec` 8: one AVC444 bitmap stream (2.2.4.5): a main view and an auxiliary view. */
export const CODEC_AVC444 = 8;
/** `Codec.codec` 9: one AVC444v2 bitmap stream (2.2.4.6), laid out as AVC444's. */
export const CODEC_AVC444V2 = 9;
/** `Codec.codec` 10 (Legacy RDP hosts): one bitmap of a legacy host's Bitmap Update, with a 6-byte header.
 * Only `salsa frame` draws it: a legacy host's session is served as V. */
export const CODEC_BITMAP = 10;
/** `Codec.codec` 11 (RemoteFX and NSCodec): one RemoteFX message, as a legacy host's surface bits or GFX's CAVIDEO
 * carries it. Only `salsa frame` draws it: such a session is served as V. */
export const CODEC_REMOTEFX = 11;
/** `Codec.codec` 12 (RemoteFX and NSCodec): one NSCodec bitmap of a legacy host's surface bits, with a 4-byte header.
 * Only `salsa frame` draws it: such a session is served as V. */
export const CODEC_NSCODEC = 12;
/** `Codec.codec` 13 (Tight's JPEG): one JPEG image of exactly the rect's size (SOF0 to SOF2, 8 bits, 1 or 3
 * components), as a VNC server's Tight JPEG rect carries it, while a passthrough primary on the LAN watches. */
export const CODEC_JPEG = 13;
/** The largest surface side, and the largest rect side, in pixels. */
export const MAX_SIDE = 8192;
/** The largest x or y of a rect's or a point's top left. */
export const MAX_COORD = MAX_SIDE - 1;
/** The most values `SurfaceToSurface.points` and `CacheToSurface.points` hold: 256 points. */
export const MAX_POINT_VALUES = 512;
/** The most values `SolidFill.rects` holds: 256 rects. */
export const MAX_RECT_VALUES = 1024;
/** The largest cache slot (rule 7). */
export const MAX_CACHE_SLOT = 25_600;

export const EPOCH_REASONS = ['start', 'resize', 'refresh', 'reset'] as const;
export type EpochReason = (typeof EPOCH_REASONS)[number];

/** Resets everything: surfaces and codec contexts. */
export interface Epoch {
  type: 'Epoch';
  epoch: number;
  reason: EpochReason;
}

/** Makes a surface, opaque black. */
export interface CreateSurface {
  type: 'CreateSurface';
  surface: number;
  width: number;
  height: number;
}

/** A codec payload for a rect of a surface. */
export interface Codec {
  type: 'Codec';
  surface: number;
  codec: number;
  x: number;
  y: number;
  width: number;
  height: number;
  payload: Uint8Array;
}

/** The first bytes of the next `Codec`'s payload (README §6b, rule 9): a payload over one message
 * goes as parts and then its `Codec`, which the display worker joins before the rules. */
export interface CodecPart {
  type: 'CodecPart';
  codec: number;
  payload: Uint8Array;
}

/** The most bytes a `Codec`'s payload holds once its parts are joined (rule 9): 16 MiB. */
export const MAX_JOINED = 16 * 1024 * 1024;

/** Copies `rect` (x, y, width, height) of `source` to each point (x, y) of `destination`. */
export interface SurfaceToSurface {
  type: 'SurfaceToSurface';
  source: number;
  rect: [number, number, number, number];
  destination: number;
  points: number[];
}

export interface FrameBegin {
  type: 'FrameBegin';
  frame: number;
}

export interface FrameEnd {
  type: 'FrameEnd';
  frame: number;
}

/** Makes (or resizes) a layout epoch's output, opaque black. */
export interface Layout {
  type: 'Layout';
  width: number;
  height: number;
}

/** Removes a surface. */
export interface DeleteSurface {
  type: 'DeleteSurface';
  surface: number;
}

/** Places a surface's top left at (x, y) of the output. */
export interface MapSurfaceToOutput {
  type: 'MapSurfaceToOutput';
  surface: number;
  x: number;
  y: number;
}

/** Paints each rect (x, y, width, height) of the surface with the colour (R, G, B), opaque. */
export interface SolidFill {
  type: 'SolidFill';
  surface: number;
  color: Uint8Array;
  rects: number[];
}

/** Copies the rect's pixels into the cache slot. */
export interface SurfaceToCache {
  type: 'SurfaceToCache';
  surface: number;
  slot: number;
  rect: [number, number, number, number];
}

/** Copies the slot's bitmap to each point (x, y) of the surface. */
export interface CacheToSurface {
  type: 'CacheToSurface';
  slot: number;
  surface: number;
  points: number[];
}

/** Empties the cache slot. */
export interface EvictCache {
  type: 'EvictCache';
  slot: number;
}

/** One display message, packed (README §6b): the next bytes of the attachment's zstd stream,
 * which unpack to exactly one message. Only an attachment that asked for `pack` gets it; the
 * display worker unpacks it before anything else sees the stream. */
export interface Packed {
  type: 'Packed';
  data: Uint8Array;
  /** With it, `data` unpacks to that many messages (1–4096), none a `Packed`: each one's length,
   * a u32 little-endian, then its bytes. Only to a client whose `Hello` said `packed_many`. */
  count?: number;
}

export type DisplayMessage =
  | Epoch
  | CreateSurface
  | Codec
  | SurfaceToSurface
  | FrameBegin
  | FrameEnd
  | Layout
  | DeleteSurface
  | MapSurfaceToOutput
  | SolidFill
  | SurfaceToCache
  | CacheToSurface
  | EvictCache
  | Packed
  | CodecPart;

export function encodeDisplay(m: DisplayMessage): Uint8Array {
  const w = new MessageWriter(DisplayMsgType[m.type]);
  switch (m.type) {
    case 'Epoch':
      w.uint(1, m.epoch).string(2, m.reason);
      break;
    case 'CreateSurface':
      w.uint(1, m.surface).uint(2, m.width).uint(3, m.height);
      break;
    case 'Codec':
      w.uint(1, m.surface).uint(2, m.codec).uint(3, m.x).uint(4, m.y).uint(5, m.width).uint(6, m.height).bytes(7, m.payload);
      break;
    case 'SurfaceToSurface':
      w.uint(1, m.source).uints(2, m.rect).uint(3, m.destination).uints(4, m.points);
      break;
    case 'FrameBegin':
    case 'FrameEnd':
      w.uint(1, m.frame);
      break;
    case 'Layout':
      w.uint(1, m.width).uint(2, m.height);
      break;
    case 'DeleteSurface':
      w.uint(1, m.surface);
      break;
    case 'MapSurfaceToOutput':
      w.uint(1, m.surface).uint(2, m.x).uint(3, m.y);
      break;
    case 'SolidFill':
      w.uint(1, m.surface).bytes(2, m.color).uints(3, m.rects);
      break;
    case 'SurfaceToCache':
      w.uint(1, m.surface).uint(2, m.slot).uints(3, m.rect);
      break;
    case 'CacheToSurface':
      w.uint(1, m.slot).uint(2, m.surface).uints(3, m.points);
      break;
    case 'EvictCache':
      w.uint(1, m.slot);
      break;
    case 'Packed':
      w.bytes(1, m.data);
      if (m.count !== undefined) w.uint(2, m.count);
      break;
    case 'CodecPart':
      w.uint(1, m.codec).bytes(2, m.payload);
      break;
  }
  return w.finish();
}

const surfaceId = (raw: Uint8Array): number => inRange(uint(raw), 1, 0xffff);
/** A surface or rect side: 1–`MAX_SIDE`. */
export const surfaceSide = (raw: Uint8Array): number => inRange(uint(raw), 1, MAX_SIDE);
const coord = (raw: Uint8Array): number => inRange(uint(raw), 0, MAX_COORD);

function epochReason(raw: Uint8Array): EpochReason {
  const s = string(raw);
  const reason = EPOCH_REASONS.find((r) => r === s);
  if (reason === undefined) throw new DecodeError('invalid_value');
  return reason;
}

function codecId(raw: Uint8Array): number {
  const codec = uint(raw);
  return inRange(codec, CODEC_ZSTD_RAW, CODEC_JPEG);
}

function rectValue(raw: Uint8Array): [number, number, number, number] {
  const v = uints(raw);
  if (v.length !== 4) throw new DecodeError('invalid_value');
  const [x, y, w, h] = v as [number, number, number, number];
  return [inRange(x, 0, MAX_COORD), inRange(y, 0, MAX_COORD), inRange(w, 1, MAX_SIDE), inRange(h, 1, MAX_SIDE)];
}

function pointsValue(raw: Uint8Array): number[] {
  const v = uints(raw);
  if (v.length === 0 || v.length % 2 !== 0 || v.length > MAX_POINT_VALUES) throw new DecodeError('invalid_value');
  for (const p of v) inRange(p, 0, MAX_COORD);
  return v;
}

const cacheSlot = (raw: Uint8Array): number => inRange(uint(raw), 1, MAX_CACHE_SLOT);
/** The most display messages one `Packed` carries. */
export const MAX_PACKED = 4096;
const packedCount = (raw: Uint8Array): number => inRange(uint(raw), 1, MAX_PACKED);

function colorValue(raw: Uint8Array): Uint8Array {
  if (raw.length !== 3) throw new DecodeError('invalid_value');
  return bytes(raw);
}

function rectsValue(raw: Uint8Array): number[] {
  const v = uints(raw);
  if (v.length === 0 || v.length % 4 !== 0 || v.length > MAX_RECT_VALUES) throw new DecodeError('invalid_value');
  v.forEach((n, i) => (i % 4 < 2 ? inRange(n, 0, MAX_COORD) : inRange(n, 1, MAX_SIDE)));
  return v;
}

/** A `Codec` message's fields, checked. */
function codecOf(fields: ReturnType<typeof readMessage>[1]): Codec {
  const f = collect(fields, { 1: surfaceId, 2: codecId, 3: coord, 4: coord, 5: surfaceSide, 6: surfaceSide, 7: nonEmptyBytes });
  return {
    type: 'Codec',
    surface: required(f.get(1) as number | undefined),
    codec: required(f.get(2) as number | undefined),
    x: required(f.get(3) as number | undefined),
    y: required(f.get(4) as number | undefined),
    width: required(f.get(5) as number | undefined),
    height: required(f.get(6) as number | undefined),
    payload: required(f.get(7) as Uint8Array | undefined),
  };
}

/** `bytesIn` as a `Codec`, decoded as `decodeDisplay` decodes one (and refused as it refuses
 * one), or `null` for a message of another type: for a reader that looks at codecs alone, which
 * needs none of the other messages' decoders (the page's player, playback.ts). */
export function decodeCodec(bytesIn: Uint8Array): Codec | null {
  const [msgType, fields] = readMessage(bytesIn);
  return msgType === DisplayMsgType.Codec ? codecOf(fields) : null;
}

export function decodeDisplay(bytesIn: Uint8Array): DisplayMessage {
  const [msgType, fields] = readMessage(bytesIn);
  switch (msgType) {
    case DisplayMsgType.Epoch: {
      const f = collect(fields, { 1: positive, 2: epochReason });
      return {
        type: 'Epoch',
        epoch: required(f.get(1) as number | undefined),
        reason: required(f.get(2) as EpochReason | undefined),
      };
    }
    case DisplayMsgType.CreateSurface: {
      const f = collect(fields, { 1: surfaceId, 2: surfaceSide, 3: surfaceSide });
      return {
        type: 'CreateSurface',
        surface: required(f.get(1) as number | undefined),
        width: required(f.get(2) as number | undefined),
        height: required(f.get(3) as number | undefined),
      };
    }
    case DisplayMsgType.Codec:
      return codecOf(fields);
    case DisplayMsgType.SurfaceToSurface: {
      const f = collect(fields, { 1: surfaceId, 2: rectValue, 3: surfaceId, 4: pointsValue });
      return {
        type: 'SurfaceToSurface',
        source: required(f.get(1) as number | undefined),
        rect: required(f.get(2) as [number, number, number, number] | undefined),
        destination: required(f.get(3) as number | undefined),
        points: required(f.get(4) as number[] | undefined),
      };
    }
    case DisplayMsgType.FrameBegin:
    case DisplayMsgType.FrameEnd: {
      const f = collect(fields, { 1: positive });
      const frame = required(f.get(1) as number | undefined);
      return msgType === DisplayMsgType.FrameBegin ? { type: 'FrameBegin', frame } : { type: 'FrameEnd', frame };
    }
    case DisplayMsgType.Layout: {
      const f = collect(fields, { 1: surfaceSide, 2: surfaceSide });
      return {
        type: 'Layout',
        width: required(f.get(1) as number | undefined),
        height: required(f.get(2) as number | undefined),
      };
    }
    case DisplayMsgType.DeleteSurface: {
      const f = collect(fields, { 1: surfaceId });
      return { type: 'DeleteSurface', surface: required(f.get(1) as number | undefined) };
    }
    case DisplayMsgType.MapSurfaceToOutput: {
      const f = collect(fields, { 1: surfaceId, 2: coord, 3: coord });
      return {
        type: 'MapSurfaceToOutput',
        surface: required(f.get(1) as number | undefined),
        x: required(f.get(2) as number | undefined),
        y: required(f.get(3) as number | undefined),
      };
    }
    case DisplayMsgType.SolidFill: {
      const f = collect(fields, { 1: surfaceId, 2: colorValue, 3: rectsValue });
      return {
        type: 'SolidFill',
        surface: required(f.get(1) as number | undefined),
        color: required(f.get(2) as Uint8Array | undefined),
        rects: required(f.get(3) as number[] | undefined),
      };
    }
    case DisplayMsgType.SurfaceToCache: {
      const f = collect(fields, { 1: surfaceId, 2: cacheSlot, 3: rectValue });
      return {
        type: 'SurfaceToCache',
        surface: required(f.get(1) as number | undefined),
        slot: required(f.get(2) as number | undefined),
        rect: required(f.get(3) as [number, number, number, number] | undefined),
      };
    }
    case DisplayMsgType.CacheToSurface: {
      const f = collect(fields, { 1: cacheSlot, 2: surfaceId, 3: pointsValue });
      return {
        type: 'CacheToSurface',
        slot: required(f.get(1) as number | undefined),
        surface: required(f.get(2) as number | undefined),
        points: required(f.get(3) as number[] | undefined),
      };
    }
    case DisplayMsgType.EvictCache: {
      const f = collect(fields, { 1: cacheSlot });
      return { type: 'EvictCache', slot: required(f.get(1) as number | undefined) };
    }
    case DisplayMsgType.Packed: {
      const f = collect(fields, { 1: nonEmptyBytes, 2: packedCount });
      const count = f.get(2) as number | undefined;
      return { type: 'Packed', data: required(f.get(1) as Uint8Array | undefined), ...(count === undefined ? {} : { count }) };
    }
    case DisplayMsgType.CodecPart: {
      const f = collect(fields, { 1: codecId, 2: nonEmptyBytes });
      return {
        type: 'CodecPart',
        codec: required(f.get(1) as number | undefined),
        payload: required(f.get(2) as Uint8Array | undefined),
      };
    }
    default:
      throw new DecodeError('unknown_message_type');
  }
}
