// A look at the desktop for the app's own page: what the canvas shows as a PNG small enough for a
// model, the part around a point for a person, and whether the screen hid what was typed since an
// earlier look (hidden.ts). Made here, off the page's thread. A step of Teach a skill is one, and
// an Ask's picture. A demonstration's looks are kept, as PNGs of the whole screen, for whoever asks
// where they show what was typed in a field (cover.ts), until they are let go.

import { type Typing, coversOf, typingOf } from './cover.ts';
import { type Pixels, hidTyping } from './hidden.ts';
import type { Cover, Look, LookAsk } from './protocol.ts';

/** The most of the screen shown around a point. */
const PART = [360, 96] as const;

function canvasOf(width: number, height: number): readonly [OffscreenCanvas, OffscreenCanvasRenderingContext2D] {
  const canvas = new OffscreenCanvas(width, height);
  return [canvas, canvas.getContext('2d')!];
}

async function bytesOf(png: Blob): Promise<Uint8Array> {
  return new Uint8Array(await png.arrayBuffer());
}

/** The part of `image` around (x, y), with a ring there. */
function partAt(image: ImageData, [x, y]: readonly [number, number]): OffscreenCanvas {
  const [width, height] = [Math.min(PART[0], image.width), Math.min(PART[1], image.height)];
  const [canvas, context] = canvasOf(width, height);
  const left = Math.max(0, Math.min(image.width - width, Math.round(x - width / 2)));
  const top = Math.max(0, Math.min(image.height - height, Math.round(y - height / 2)));
  context.putImageData(image, -left, -top);
  // White around the colour, so that it shows on any screen.
  for (const [style, line] of [['#fff', 6], ['#c2410c', 3]] as const) {
    context.strokeStyle = style;
    context.lineWidth = line;
    context.beginPath();
    context.arc(x - left, y - top, 14, 0, 2 * Math.PI);
    context.stroke();
  }
  return canvas;
}

/** A demonstration's looks so far: each one's screen (null: it couldn't be read) and how much
 * smaller its picture is; and what was typed, with the look it was first seen by. */
let looks: { readonly screen: Blob | null; readonly scale: readonly [number, number] }[] = [];
let typings: { readonly field: number; readonly from: number; readonly typing: Typing }[] = [];

/** Where each look of the demonstration shows what was typed in `fields`, on its picture: a look is
 * searched for each of them, so only those that are asked for. With null, the looks are let go. */
export async function covers(fields: readonly number[] | null): Promise<Cover[][]> {
  if (fields === null) [looks, typings] = [[], []];
  const [shots, typed] = [looks, typings.filter((t) => fields?.includes(t.field))];
  const out: Cover[][] = [];
  for (const [i, { screen, scale: [sx, sy] }] of shots.entries()) {
    if (screen === null || typed.length === 0) {
      out.push([]);
      continue;
    }
    const image = await createImageBitmap(screen);
    const { width, height } = image;
    const context = canvasOf(width, height)[1];
    context.drawImage(image, 0, 0);
    image.close();
    const { data } = context.getImageData(0, 0, width, height);
    const rgb = new Uint8Array(width * height * 3);
    for (let p = 0; p < width * height; p++) for (let c = 0; c < 3; c++) rgb[p * 3 + c] = data[p * 4 + c]!;
    const found = coversOf(typed.map((t) => t.typing), { width, height, rgb }, (t) => i >= typed[t]!.from);
    out.push(found.flatMap((boxes, t) => boxes.map((box) => {
      const [x, y] = [Math.floor(box.left * sx), Math.floor(box.top * sy)];
      return { field: typed[t]!.field, x, y, width: Math.ceil((box.right + 1) * sx) - x, height: Math.ceil((box.bottom + 1) * sy) - y };
    })));
  }
  return out;
}

/** The screen as a look has it (null: it can't be read), and whether it is `sure` to be as it was
 * when the look was asked for: else what came of the act may be on it. */
export interface Seen {
  readonly read: Promise<Pixels | null>;
  readonly sure: boolean;
}

export const UNSEEN: Seen = { read: Promise.resolve(null), sure: false };

/** What `seen` shows, as `ask` wants it, `looked` being the look its typing is compared with. Typing
 * between two of which one isn't sure counts as hidden. */
export async function lookAt(seen: Seen, looked: Seen, ask: LookAsk, base64: (bytes: Uint8Array) => string): Promise<Look | null> {
  const typed = ask.typed ?? 0;
  // A demonstration's looks are kept in the order they are asked for. The demonstration is the one
  // of now: a look that ends after its looks were let go (`covers(null)`) adds nothing to the next.
  const [kept, keptTypings] = [looks, typings];
  const at = ask.typed === undefined ? -1 : kept.push({ screen: null, scale: [1, 1] }) - 1;
  const [now, before] = await Promise.all([seen.read, looked.read]);
  if (now === null) return null;
  const { width, height, rgb } = now;
  if (typed > 0 && before !== null && ask.goesOn !== true && ask.field !== undefined) keptTypings.push({ field: ask.field, from: at, typing: typingOf(before, now, typed) });
  const image = new ImageData(width, height);
  for (let i = 0, j = 0; i < rgb.length; i += 3, j += 4) {
    image.data.set(rgb.subarray(i, i + 3), j);
    image.data[j + 3] = 255;
  }
  const [canvas, context] = canvasOf(width, height);
  context.putImageData(image, 0, 0);
  const scale = Math.min(1, ask.fit[0] / width, ask.fit[1] / height);
  const whole = await canvas.convertToBlob();
  let [out, png] = [canvas, whole];
  if (scale < 1) {
    const [small, on] = canvasOf(Math.max(1, Math.round(width * scale)), Math.max(1, Math.round(height * scale)));
    on.drawImage(canvas, 0, 0, small.width, small.height);
    [out, png] = [small, await small.convertToBlob()];
  }
  const scales = [out.width / width, out.height / height] as const;
  if (at >= 0) kept[at] = { screen: whole, scale: scales };
  return {
    png: base64(await bytesOf(png)),
    scale: scales,
    part: ask.at === undefined ? null : base64(await bytesOf(await partAt(image, ask.at).convertToBlob())),
    hid: typed > 0 && (before === null || !seen.sure || !looked.sure || hidTyping(before, now, typed, ask.digit)),
  };
}
