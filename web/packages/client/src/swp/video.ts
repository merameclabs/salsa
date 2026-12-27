// Video-channel messages (`video/0`, channel 17): the gateway's video stream of a desktop
// session (AV1, or H.264 from a server built with it), which the display worker decodes with WebCodecs, and the stills (JPEGs, type 3).
// Server → client only. The codec checks each field's range; the video rules
// (crates/salsa-proto/README.md §6c) are the receiver's: web/packages/client/src/display/video.ts.

import { MAX_SIDE, surfaceSide } from './display.ts';
import { DecodeError } from './errors.ts';
import { MessageWriter, bool, bytes, collect, nonEmptyBytes, positive, readMessage, required, string, uint, uints } from './message.ts';

export const VideoMsgType = { VideoConfig: 1, VideoFrame: 2, Still: 3, Exact: 4, Screen: 5 } as const;

/** The most tiles a `Screen` has. */
export const MAX_SCREEN_TILES = 4096;

/** The most rects a `VideoFrame.coded` names. */
export const MAX_CODED = 64;

/** The largest `VideoConfig.width` and `height`, as a display surface's. */
export const MAX_VIDEO_SIDE = MAX_SIDE;

/** Starts a stream: the decoder's codec, the surface's size, and the picture's. */
export interface VideoConfig {
  type: 'VideoConfig';
  /** The WebCodecs codec string (`validCodec`): AV1's `av01.P.LLT.DD`, VP9's `vp09.PP.LL.DD`, or
   * H.264's `avc1.` and six lowercase hex digits. */
  codec: string;
  /** The desktop's surface size. */
  width: number;
  height: number;
  /** The decoded picture's size; its top-left picture_width × picture_height pixels are drawn
   * over the whole surface. */
  picture_width: number;
  picture_height: number;
  /** Tag 6: how the stream's YUV maps to RGB. Absent means `bt709-full`; a decoded
   * VideoConfig carries it only when it is another value, as the canonical encoding writes it. */
  color?: VideoColor;
}

/** A V stream's colour: `bt709-full` is `salsa encode`'s; `bt601-limited`
 * (matrix SMPTE 170M, limited range) is the GPU broker's, as NVENC converts RGB. */
export const VIDEO_COLORS = ['bt709-full', 'bt601-limited'] as const;
export type VideoColor = (typeof VIDEO_COLORS)[number];

/** One access unit of the config's codec (an AV1 temporal unit; an H.264 one in Annex B form). A
 * key frame is one a decoder can start at; `refine` is the same picture again at a higher
 * quality. */
export interface VideoFrame {
  type: 'VideoFrame';
  frame: number;
  key: boolean;
  refine: boolean;
  data: Uint8Array;
  /** A droppable access unit on a frame stream of its own (README §3a): the frame it follows,
   * which it is decoded right after or not at all. Absent on channel 17's own stream. */
  after?: number;
  /** The parts of the picture it codes, 1 to `MAX_CODED` rects of picture pixels (`[x, y, width,
   * height]`): everywhere else it decodes to what the access unit before it does, so a client
   * that drew that one draws these alone. Absent: the whole picture. */
  coded?: [number, number, number, number][];
}

/** A part of the desktop's picture as it is: a PNG of `width` × `height` at (`x`, `y`) of the
 * surface, drawn over the video's picture there. Sent to a client whose `Hello` said `exact`,
 * while the screen is still; a later VideoFrame draws over it where it is `coded`. */
export interface Exact {
  type: 'Exact';
  x: number;
  y: number;
  width: number;
  height: number;
  /** A PNG, non-empty; or, with `zstd`, one zstd frame of the part's pixels: `width` × `height`
   * × 4 bytes of R, G, B and 255, rows top to bottom (a `zstd-raw` payload). */
  data: Uint8Array;
  /** The part shows what the screen changed to (a small change sent as it is, with no
   * VideoFrame of it), not the stream's own picture made exact: drawing it presents a picture.
   * Present only when true. */
  fresh?: true;
  /** `data` is a zstd frame, not a PNG. Present only when true; sent only to a client whose
   * `Hello` said `exact_zstd`. */
  zstd?: true;
}

/** Why a still was sent. */
export const STILL_REASONS = ['join', 'behind', 'stills', 'budget'] as const;
export type StillReason = (typeof STILL_REASONS)[number];

/** A JPEG of the whole desktop, `width` × `height`, drawn over the whole surface. A still
 * ends the video stream: the next VideoFrame comes after a new VideoConfig. */
export interface Still {
  type: 'Still';
  /** The display frame it shows. */
  source: number;
  width: number;
  height: number;
  surface_width: number;
  surface_height: number;
  reason: StillReason;
  /** A JPEG, non-empty. */
  data: Uint8Array;
}

/** The desktop's whole picture as it is, ahead of its stream's first VideoFrame: the surface in
 * tiles, each one zstd frame of its pixels (the display channel's zstd-raw). Sent after a
 * VideoConfig to a client whose `Hello` said `screen`; the stream's key frame draws over it. */
export interface Screen {
  type: 'Screen';
  /** The surface's size: its VideoConfig's. */
  width: number;
  height: number;
  /** Each tile's x, y, width and height, inside the surface, and how many of `data`'s bytes are
   * its: 1 to MAX_SCREEN_TILES of them. */
  tiles: [number, number, number, number, number][];
  /** The tiles' zstd frames one after another, in their order. */
  data: Uint8Array;
}

export type VideoMessage = VideoConfig | VideoFrame | Still | Exact | Screen;

export function encodeVideo(m: VideoMessage): Uint8Array {
  const w = new MessageWriter(VideoMsgType[m.type]);
  switch (m.type) {
    case 'VideoConfig':
      w.string(1, m.codec).uint(2, m.width).uint(3, m.height).uint(4, m.picture_width).uint(5, m.picture_height);
      if (m.color !== undefined && m.color !== 'bt709-full') w.string(6, m.color);
      break;
    case 'VideoFrame':
      w.uint(1, m.frame).bool(2, m.key).bool(3, m.refine).bytes(4, m.data);
      if (m.after !== undefined) w.uint(5, m.after);
      if (m.coded !== undefined) {
        const packed = new Uint8Array(m.coded.length * 8);
        const view = new DataView(packed.buffer);
        m.coded.forEach((r, i) => r.forEach((side, j) => view.setUint16(i * 8 + j * 2, side)));
        w.bytes(6, packed);
      }
      break;
    case 'Exact':
      w.uint(1, m.x).uint(2, m.y).uint(3, m.width).uint(4, m.height).bytes(5, m.data);
      if (m.fresh) w.bool(6, true);
      if (m.zstd) w.bool(7, true);
      break;
    case 'Screen':
      w.uint(1, m.width).uint(2, m.height).uints(3, m.tiles.flat()).bytes(4, m.data);
      break;
    case 'Still':
      w.uint(1, m.source)
        .uint(2, m.width)
        .uint(3, m.height)
        .uint(4, m.surface_width)
        .uint(5, m.surface_height)
        .string(6, m.reason)
        .bytes(7, m.data);
      break;
  }
  return w.finish();
}

/** The codecs the gateway's video may be, as a viewer names what it decodes (`video` on `Open`,
 * `Join` and `Resume`), in the server's order of choice. */
export const VIDEO_CODECS = ['av1', 'vp9', 'h264'] as const;
export type VideoCodec = (typeof VIDEO_CODECS)[number];

/** The codec of a valid `VideoConfig.codec` string. */
export function videoCodecOf(codec: string): VideoCodec | null {
  if (!validCodec(codec)) return null;
  return codec.startsWith('av01') ? 'av1' : codec.startsWith('vp09') ? 'vp9' : 'h264';
}

/** A `video` field's names: each a codec's, in `VIDEO_CODECS`' order, none twice. */
export function validVideoCodecs(names: readonly string[]): names is VideoCodec[] {
  let last = -1;
  for (const name of names) {
    const i = (VIDEO_CODECS as readonly string[]).indexOf(name);
    if (i <= last) return false;
    last = i;
  }
  return true;
}

/** A `VideoConfig.codec`, as WebCodecs takes it: AV1's `av01.P.LLT.DD` (profile 0–2, the level's
 * index 00–31, tier `M` or `H`, bit depth 08, 10 or 12), VP9's `vp09.PP.LL.DD` (profile 00–03, a
 * two-digit level, the bit depth), or H.264's `avc1.` followed by exactly six lowercase hex
 * digits. */
export function validCodec(codec: string): boolean {
  return (
    /^avc1\.[0-9a-f]{6}$/.test(codec) ||
    /^av01\.[0-2]\.(?:[0-2][0-9]|3[01])[MH]\.(?:08|10|12)$/.test(codec) ||
    /^vp09\.0[0-3]\.[0-9]{2}\.(?:08|10|12)$/.test(codec)
  );
}

function codecValue(raw: Uint8Array): string {
  const s = string(raw);
  if (!validCodec(s)) throw new DecodeError('invalid_value');
  return s;
}

function videoColor(raw: Uint8Array): VideoColor {
  const s = string(raw);
  const color = VIDEO_COLORS.find((c) => c === s);
  if (color === undefined) throw new DecodeError('invalid_value');
  return color;
}

/** `VideoFrame.coded`: eight bytes a rect, big-endian x, y, width and height; 1 to `MAX_CODED`
 * of them, each side at least 1. */
function codedRects(raw: Uint8Array): [number, number, number, number][] {
  const n = raw.length / 8;
  if (!Number.isInteger(n) || n < 1 || n > MAX_CODED) throw new DecodeError('invalid_value');
  const view = new DataView(raw.buffer, raw.byteOffset, raw.byteLength);
  const rects: [number, number, number, number][] = [];
  for (let i = 0; i < n; i++) {
    const r = [0, 2, 4, 6].map((j) => view.getUint16(i * 8 + j)) as [number, number, number, number];
    if (r[2] < 1 || r[3] < 1) throw new DecodeError('invalid_value');
    rects.push(r);
  }
  return rects;
}

/** An `Exact`'s x or y: under the largest side. */
function place(raw: Uint8Array): number {
  const n = uint(raw);
  if (n >= MAX_VIDEO_SIDE) throw new DecodeError('invalid_value');
  return n;
}

function stillReason(raw: Uint8Array): StillReason {
  const s = string(raw);
  const reason = STILL_REASONS.find((r) => r === s);
  if (reason === undefined) throw new DecodeError('invalid_value');
  return reason;
}

export function decodeVideo(payload: Uint8Array): VideoMessage {
  const [msgType, fields] = readMessage(payload);
  switch (msgType) {
    case VideoMsgType.VideoConfig: {
      const f = collect(fields, {
        1: codecValue,
        2: surfaceSide,
        3: surfaceSide,
        4: surfaceSide,
        5: surfaceSide,
        6: videoColor,
      });
      const config: VideoConfig = {
        type: 'VideoConfig',
        codec: required(f.get(1) as string | undefined),
        width: required(f.get(2) as number | undefined),
        height: required(f.get(3) as number | undefined),
        picture_width: required(f.get(4) as number | undefined),
        picture_height: required(f.get(5) as number | undefined),
      };
      // The cross-field rule, after missing_field.
      if (config.picture_width > config.width || config.picture_height > config.height) {
        throw new DecodeError('invalid_value');
      }
      const color = f.get(6) as VideoColor | undefined;
      if (color !== undefined && color !== 'bt709-full') config.color = color;
      return config;
    }
    case VideoMsgType.VideoFrame: {
      const f = collect(fields, { 1: positive, 2: bool, 3: bool, 4: nonEmptyBytes, 5: positive, 6: codedRects });
      const frame: VideoFrame = {
        type: 'VideoFrame',
        frame: required(f.get(1) as number | undefined),
        key: required(f.get(2) as boolean | undefined),
        refine: required(f.get(3) as boolean | undefined),
        data: required(f.get(4) as Uint8Array | undefined),
      };
      const after = f.get(5) as number | undefined;
      if (after !== undefined) frame.after = after;
      const coded = f.get(6) as [number, number, number, number][] | undefined;
      if (coded !== undefined) frame.coded = coded;
      return frame;
    }
    case VideoMsgType.Exact: {
      const f = collect(fields, { 1: place, 2: place, 3: surfaceSide, 4: surfaceSide, 5: nonEmptyBytes, 6: bool, 7: bool });
      return {
        type: 'Exact',
        x: required(f.get(1) as number | undefined),
        y: required(f.get(2) as number | undefined),
        width: required(f.get(3) as number | undefined),
        height: required(f.get(4) as number | undefined),
        data: required(f.get(5) as Uint8Array | undefined),
        ...(f.get(6) === true ? { fresh: true as const } : {}),
        ...(f.get(7) === true ? { zstd: true as const } : {}),
      };
    }
    case VideoMsgType.Still: {
      const f = collect(fields, {
        1: uint,
        2: surfaceSide,
        3: surfaceSide,
        4: surfaceSide,
        5: surfaceSide,
        6: stillReason,
        7: nonEmptyBytes,
      });
      const still: Still = {
        type: 'Still',
        source: required(f.get(1) as number | undefined),
        width: required(f.get(2) as number | undefined),
        height: required(f.get(3) as number | undefined),
        surface_width: required(f.get(4) as number | undefined),
        surface_height: required(f.get(5) as number | undefined),
        reason: required(f.get(6) as StillReason | undefined),
        data: required(f.get(7) as Uint8Array | undefined),
      };
      // The surface rules, after missing_field.
      if (still.width > still.surface_width || still.height > still.surface_height) {
        throw new DecodeError('invalid_value');
      }
      return still;
    }
    case VideoMsgType.Screen: {
      const f = collect(fields, { 1: surfaceSide, 2: surfaceSide, 3: screenTiles, 4: bytes });
      const screen: Screen = {
        type: 'Screen',
        width: required(f.get(1) as number | undefined),
        height: required(f.get(2) as number | undefined),
        tiles: required(f.get(3) as Screen['tiles'] | undefined),
        data: required(f.get(4) as Uint8Array | undefined),
      };
      // The cross-field rules, after missing_field: each tile inside the surface, and the data
      // as long as they say.
      let length = 0;
      for (const [x, y, w, h, n] of screen.tiles) {
        if (x + w > screen.width || y + h > screen.height) throw new DecodeError('invalid_value');
        length += n;
      }
      if (length !== screen.data.length) throw new DecodeError('invalid_value');
      return screen;
    }
    default:
      throw new DecodeError('unknown_message_type');
  }
}

/** A `Screen`'s tiles: fives, 1 to MAX_SCREEN_TILES of them, each with sides and bytes. */
function screenTiles(raw: Uint8Array): Screen['tiles'] {
  const values = uints(raw);
  const n = values.length / 5;
  if (!Number.isInteger(n) || n < 1 || n > MAX_SCREEN_TILES) throw new DecodeError('invalid_value');
  const tiles: Screen['tiles'] = [];
  for (let i = 0; i < values.length; i += 5) {
    const t = values.slice(i, i + 5) as Screen['tiles'][number];
    if (t[0] > MAX_VIDEO_SIDE || t[1] > MAX_VIDEO_SIDE || t[2] < 1 || t[2] > MAX_VIDEO_SIDE || t[3] < 1 || t[3] > MAX_VIDEO_SIDE || t[4] < 1 || t[4] > 0xffffffff) {
      throw new DecodeError('invalid_value');
    }
    tiles.push(t);
  }
  return tiles;
}
