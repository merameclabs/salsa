// Channel ids, and the message registry each channel uses.

import { type AudioMessage, decodeAudio, encodeAudio } from './audio.ts';
import { type ClipboardMessage, decodeClipboard, encodeClipboard } from './clipboard.ts';
import { type ControlMessage, decodeControl, encodeControl } from './control.ts';
import { type CursorMessage, decodeCursor, encodeCursor } from './cursor.ts';
import { type DisplayMessage, decodeDisplay, encodeDisplay } from './display.ts';
import { DecodeError } from './errors.ts';
import { type FeedbackMessage, decodeFeedback, encodeFeedback } from './feedback.ts';
import { type InputMessage, decodeInput, encodeInput } from './input.ts';
import { readMessage } from './message.ts';
import { type TerminalMessage, decodeTerminal, encodeTerminal } from './terminal.ts';
import { type VideoMessage, decodeVideo, encodeVideo } from './video.ts';

export const Channel = {
  control: 0,
  input: 1,
  feedback: 2,
  terminal: 3,
  cursor: 4,
  stills: 5,
  clipboard: 6,
  audio: 7,
} as const;

/** Ids 8–15 are reserved; dynamic channels start here. */
export const FIRST_DYNAMIC_CHANNEL = 16;
/** `display/0`: the display channel of output 0, a desktop session's main channel. */
export const DISPLAY_CHANNEL = 16;
/** `video/0`: the gateway's video stream of a desktop session. Server → client only. */
export const VIDEO_CHANNEL = 17;

/** A decoded message, tagged with the channel registry that decoded it. */
export type ChannelMessage =
  | { channel: typeof Channel.control; message: ControlMessage }
  | { channel: typeof Channel.input; message: InputMessage }
  | { channel: typeof Channel.feedback; message: FeedbackMessage }
  | { channel: typeof Channel.terminal; message: TerminalMessage }
  | { channel: typeof Channel.cursor; message: CursorMessage }
  | { channel: typeof Channel.clipboard; message: ClipboardMessage }
  | { channel: typeof DISPLAY_CHANNEL; message: DisplayMessage }
  | { channel: typeof VIDEO_CHANNEL; message: VideoMessage }
  | { channel: typeof Channel.audio; message: AudioMessage };

/**
 * Decodes a whole message received on `channel` with that channel's registry. A channel that
 * has no messages yet reports every message as `unknown_message_type`.
 */
export function decodeMessage(channel: number, payload: Uint8Array): ChannelMessage {
  if (channel === Channel.control) return { channel, message: decodeControl(payload) };
  if (channel === Channel.input) return { channel, message: decodeInput(payload) };
  if (channel === Channel.feedback) return { channel, message: decodeFeedback(payload) };
  if (channel === Channel.terminal) return { channel, message: decodeTerminal(payload) };
  if (channel === Channel.cursor) return { channel, message: decodeCursor(payload) };
  if (channel === Channel.clipboard) return { channel, message: decodeClipboard(payload) };
  if (channel === DISPLAY_CHANNEL) return { channel, message: decodeDisplay(payload) };
  if (channel === VIDEO_CHANNEL) return { channel, message: decodeVideo(payload) };
  if (channel === Channel.audio) return { channel, message: decodeAudio(payload) };
  readMessage(payload);
  throw new DecodeError('unknown_message_type');
}

export function encodeMessage(m: ChannelMessage): Uint8Array {
  switch (m.channel) {
    case Channel.control:
      return encodeControl(m.message);
    case Channel.input:
      return encodeInput(m.message);
    case Channel.feedback:
      return encodeFeedback(m.message);
    case Channel.terminal:
      return encodeTerminal(m.message);
    case Channel.cursor:
      return encodeCursor(m.message);
    case Channel.clipboard:
      return encodeClipboard(m.message);
    case DISPLAY_CHANNEL:
      return encodeDisplay(m.message);
    case VIDEO_CHANNEL:
      return encodeVideo(m.message);
    case Channel.audio:
      return encodeAudio(m.message);
  }
}
