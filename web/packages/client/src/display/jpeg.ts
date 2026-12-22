// Tight's JPEG (codec 13, README §6b): a VNC server's JPEG of exactly its rect's size, passed
// through to a passthrough primary on a LAN. Its header is checked here as salsa-proto's
// `JpegHeader::parse` checks it, and the browser's own decoder (`createImageBitmap`) decodes it,
// off the page's thread, in the display worker; the rects path draws it in message order
// (worker.ts holds the messages after it meanwhile).

import { DisplayError } from './model.ts';

/** What a JPEG's frame header says: its size and its components. */
export interface JpegHeader {
  width: number;
  height: number;
  components: number;
}

/** The frame header of a JPEG that starts with SOI, or null when it isn't one the decoders take:
 * a frame other than SOF0 to SOF2, a precision other than 8 bits, a component count other than 1
 * or 3, a side of 0 or over 8192, or a scan, an end or the data's end before the frame. */
export function jpegHeader(payload: Uint8Array): JpegHeader | null {
  if (payload[0] !== 0xff || payload[1] !== 0xd8) return null;
  let at = 2;
  for (;;) {
    // A marker, after any fill bytes; then a segment with its length.
    if (payload[at] !== 0xff) return null;
    while (payload[at] === 0xff) at += 1;
    const marker = payload[at];
    if (marker === undefined || at + 2 >= payload.length) return null;
    const len = (payload[at + 1]! << 8) | payload[at + 2]!;
    const end = at + 1 + len;
    if (len < 2 || end > payload.length) return null;
    const segment = payload.subarray(at + 3, end);
    if (marker >= 0xc0 && marker <= 0xc2) {
      if (segment.length < 6) return null;
      const header = {
        width: (segment[3]! << 8) | segment[4]!,
        height: (segment[1]! << 8) | segment[2]!,
        components: segment[5]!,
      };
      const side = (n: number) => n >= 1 && n <= 8192;
      const ok =
        segment[0] === 8 &&
        (header.components === 1 || header.components === 3) &&
        side(header.width) &&
        side(header.height) &&
        segment.length === 6 + 3 * header.components;
      return ok ? header : null;
    }
    // DHT, JPG and DAC aren't frames; any other SOF is one the decoders don't take. Tables,
    // restart intervals, application data and comments come before the frame.
    const skipped =
      marker === 0xc4 ||
      marker === 0xc8 ||
      marker === 0xcc ||
      marker === 0xdb ||
      marker === 0xdd ||
      (marker >= 0xe0 && marker <= 0xef) ||
      marker === 0xfe;
    if (!skipped) return null;
    at = end;
  }
}

/** A JPEG payload for a `width` × `height` rect, decoded to RGBA. Rule 6 breaks for one whose
 * header isn't one, whose size isn't the rect's, or that doesn't decode to it. */
export async function decodeJpeg(payload: Uint8Array, width: number, height: number): Promise<Uint8ClampedArray> {
  const header = jpegHeader(payload);
  if (header === null) {
    throw new DisplayError(6, `a jpeg payload whose frame isn't SOF0 to SOF2 of 8 bits with 1 or 3 components for ${width}x${height}`);
  }
  if (header.width !== width || header.height !== height) {
    throw new DisplayError(6, `a jpeg payload of ${header.width}x${header.height} for ${width}x${height}`);
  }
  let bitmap: ImageBitmap;
  try {
    const blob = new Blob([payload as Uint8Array<ArrayBuffer>], { type: 'image/jpeg' });
    bitmap = await createImageBitmap(blob, { colorSpaceConversion: 'none', premultiplyAlpha: 'none' });
  } catch {
    throw new DisplayError(6, `a jpeg payload that doesn't decode for ${width}x${height}`);
  }
  try {
    if (bitmap.width !== width || bitmap.height !== height) {
      throw new DisplayError(6, `a jpeg payload that decodes to ${bitmap.width}x${bitmap.height} for ${width}x${height}`);
    }
    const canvas = new OffscreenCanvas(width, height);
    const context = canvas.getContext('2d', { willReadFrequently: true });
    if (context === null) throw new DisplayError(6, 'a jpeg payload with no 2D context to read it by');
    context.drawImage(bitmap, 0, 0);
    return context.getImageData(0, 0, width, height).data;
  } finally {
    bitmap.close();
  }
}
