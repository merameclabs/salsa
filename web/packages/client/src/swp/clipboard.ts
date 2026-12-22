// Clipboard-channel messages (channel 6): a desktop session's clipboard, both ways.
// Client → server it is the controller's local clipboard, at a paste; server → client it is what
// was copied on the target, for the controller's connection only. `Text` is text alone; `Rich`
// (the rich clipboard) carries every format of one copy: text, HTML and a PNG image, each
// optional, with HTML or the image present.

import { DecodeError } from './errors.ts';
import { MessageWriter, bytes, collect, readMessage, required, string, utf8Length } from './message.ts';

export const ClipboardMsgType = { Text: 1, Rich: 2 } as const;

/** The most bytes of UTF-8 a `Text` carries, and a `Rich`'s text or HTML. */
export const MAX_CLIPBOARD_TEXT = 1024 * 1024;
/** The most bytes of a `Rich`'s PNG image. */
export const MAX_CLIPBOARD_IMAGE = 8 * 1024 * 1024;
/** The most bytes of a whole `Rich`: its three formats at their largest, and their headers. */
export const MAX_CLIPBOARD_RICH = 2 * MAX_CLIPBOARD_TEXT + MAX_CLIPBOARD_IMAGE + 32;
/** The eight bytes every PNG file starts with. */
export const PNG_SIGNATURE = Uint8Array.of(0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a);

/** Clipboard text: 1 to 1,048,576 bytes of UTF-8. */
export interface ClipboardText {
  type: 'Text';
  text: string;
}

/** One copy's every format. An absent format is left out, not `undefined`. */
export interface ClipboardRich {
  type: 'Rich';
  text?: string;
  html?: string;
  png?: Uint8Array;
}

export type ClipboardMessage = ClipboardText | ClipboardRich;

/** What a log line may say of a clipboard message: its sizes, never its content. */
export function describeClipboard(m: ClipboardMessage): string {
  if (m.type === 'Text') return `Text { bytes: ${utf8Length(m.text)} }`;
  const size = (n: number | undefined) => (n === undefined ? 'None' : `Some(${n})`);
  return `Rich { text: ${size(m.text === undefined ? undefined : utf8Length(m.text))}, html: ${size(
    m.html === undefined ? undefined : utf8Length(m.html),
  )}, png: ${size(m.png?.length)} }`;
}

export function encodeClipboard(m: ClipboardMessage): Uint8Array {
  const w = new MessageWriter(ClipboardMsgType[m.type]);
  if (m.type === 'Text') return w.string(1, m.text).finish();
  if (m.text !== undefined) w.string(1, m.text);
  if (m.html !== undefined) w.string(2, m.html);
  if (m.png !== undefined) w.bytes(3, m.png);
  return w.finish();
}

function text(raw: Uint8Array): string {
  if (raw.length === 0 || raw.length > MAX_CLIPBOARD_TEXT) throw new DecodeError('invalid_value');
  return string(raw);
}

/** Whether `data` starts with the PNG signature and holds more than it. */
export function isPng(data: Uint8Array): boolean {
  return data.length > PNG_SIGNATURE.length && PNG_SIGNATURE.every((b, i) => data[i] === b);
}

function png(raw: Uint8Array): Uint8Array {
  if (raw.length > MAX_CLIPBOARD_IMAGE || !isPng(raw)) throw new DecodeError('invalid_value');
  return bytes(raw);
}

export function decodeClipboard(payload: Uint8Array): ClipboardMessage {
  const [msgType, fields] = readMessage(payload);
  if (msgType === ClipboardMsgType.Text) {
    const f = collect(fields, { 1: text });
    return { type: 'Text', text: required(f.get(1) as string | undefined) };
  }
  if (msgType !== ClipboardMsgType.Rich) throw new DecodeError('unknown_message_type');
  const f = collect(fields, { 1: text, 2: text, 3: png });
  const m: ClipboardRich = { type: 'Rich' };
  if (f.has(1)) m.text = f.get(1) as string;
  if (f.has(2)) m.html = f.get(2) as string;
  if (f.has(3)) m.png = f.get(3) as Uint8Array;
  if (m.html === undefined && m.png === undefined) {
    throw new DecodeError(m.text === undefined ? 'missing_field' : 'invalid_value');
  }
  return m;
}
