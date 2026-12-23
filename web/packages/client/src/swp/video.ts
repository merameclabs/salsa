// Video-channel messages (`video/0`, channel 17): the gateway's video stream of a desktop
// session (AV1, or H.264 from a server built with it), which the display worker decodes with WebCodecs, and the stills (JPEGs, type 3).
// Server → client only. The codec checks each field's range; the video rules
// (crates/salsa-proto/README.md §6c) are the receiver's: web/packages/client/src/display/video.ts.

import { MAX_SIDE, surfaceSide } from './display.ts';
import { DecodeError } from './errors.ts';
import { MessageWriter, bool, collect, nonEmptyBytes, positive, readMessage, required, string, uint } from './message.ts';

export const VideoMsgType = { VideoConfig: 1, VideoFrame: 2, Still: 3 } as const;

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

export type VideoMessage = VideoConfig | VideoFrame | Still;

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
      const f = collect(fields, { 1: positive, 2: bool, 3: bool, 4: nonEmptyBytes, 5: positive });
      const frame: VideoFrame = {
        type: 'VideoFrame',
        frame: required(f.get(1) as number | undefined),
        key: required(f.get(2) as boolean | undefined),
        refine: required(f.get(3) as boolean | undefined),
        data: required(f.get(4) as Uint8Array | undefined),
      };
      const after = f.get(5) as number | undefined;
      if (after !== undefined) frame.after = after;
      return frame;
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
    default:
      throw new DecodeError('unknown_message_type');
  }
}
