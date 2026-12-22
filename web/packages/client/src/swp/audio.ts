// Audio-channel messages (channel 7): a desktop session's sound, server → client only.
// `OpusFrame` is what the gateway encodes; `AacFrame` is AAC-LC a Windows host sent, passed through
// to a viewer that asked for `audio: 'aac'`.

import { DecodeError } from './errors.ts';
import { MessageWriter, bytes, collect, positive, readMessage, required } from './message.ts';

export const AudioMsgType = { OpusFrame: 1, AacFrame: 2 } as const;

/** The largest Opus packet (RFC 6716): `OpusFrame.opus` and `.red` are 1 to this many bytes. */
export const MAX_OPUS_PACKET = 1275;
/** The largest AAC access unit (6,144 bits a channel, two channels): `AacFrame.aac` is 1 to this many bytes. */
export const MAX_AAC_FRAME = 1536;
/** `AacFrame.config` is an AudioSpecificConfig of 2 to this many bytes. */
export const MAX_AAC_CONFIG = 16;
/** The largest channel-7 message a client reassembles. */
export const MAX_AUDIO_MESSAGE = 4096;

/** One 20 ms Opus frame of the session's sound, 48 kHz and two channels. */
export interface OpusFrame {
  type: 'OpusFrame';
  /** At least 1: one more for each 20 ms frame the gateway encodes, so a missing one is lost. */
  seq: number;
  /** One Opus packet, 1–1,275 bytes. */
  opus: Uint8Array;
  /** The packet of frame `seq − 1` (RED at distance 1), on datagrams only. */
  red?: Uint8Array;
}

/** One AAC-LC access unit of the session's sound, as the host sent it. */
export interface AacFrame {
  type: 'AacFrame';
  /** At least 1: numbered as `OpusFrame.seq`, on the same count. */
  seq: number;
  /** One raw access unit (no ADTS header), 1–1,536 bytes. */
  aac: Uint8Array;
  /** The stream's AudioSpecificConfig, 2–16 bytes: `AudioDecoder`'s description. */
  config: Uint8Array;
}

export type AudioMessage = OpusFrame | AacFrame;

export function encodeAudio(m: AudioMessage): Uint8Array {
  const w = new MessageWriter(AudioMsgType[m.type]);
  if (m.type === 'AacFrame') {
    w.uint(1, m.seq).bytes(2, m.aac).bytes(3, m.config);
    return w.finish();
  }
  w.uint(1, m.seq).bytes(2, m.opus);
  if (m.red !== undefined) w.bytes(3, m.red);
  return w.finish();
}

function sized(min: number, max: number): (raw: Uint8Array) => Uint8Array {
  return (raw) => {
    if (raw.length < min || raw.length > max) throw new DecodeError('invalid_value');
    return bytes(raw);
  };
}

function opusPacket(raw: Uint8Array): Uint8Array {
  if (raw.length === 0 || raw.length > MAX_OPUS_PACKET) throw new DecodeError('invalid_value');
  return bytes(raw);
}

export function decodeAudio(payload: Uint8Array): AudioMessage {
  const [msgType, fields] = readMessage(payload);
  switch (msgType) {
    case AudioMsgType.OpusFrame: {
      const f = collect(fields, { 1: positive, 2: opusPacket, 3: opusPacket });
      const frame: OpusFrame = {
        type: 'OpusFrame',
        seq: required(f.get(1) as number | undefined),
        opus: required(f.get(2) as Uint8Array | undefined),
      };
      const red = f.get(3) as Uint8Array | undefined;
      if (red !== undefined) frame.red = red;
      return frame;
    }
    case AudioMsgType.AacFrame: {
      const f = collect(fields, { 1: positive, 2: sized(1, MAX_AAC_FRAME), 3: sized(2, MAX_AAC_CONFIG) });
      return {
        type: 'AacFrame',
        seq: required(f.get(1) as number | undefined),
        aac: required(f.get(2) as Uint8Array | undefined),
        config: required(f.get(3) as Uint8Array | undefined),
      };
    }
    default:
      throw new DecodeError('unknown_message_type');
  }
}
