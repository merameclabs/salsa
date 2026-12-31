// The guides' screenshots, taken by the tests. A
// guide names a picture as `![what it shows](images/NAME.png)`, and the test that shows it calls
// `guideShot(locator, 'NAME.png')` at that moment. docs/development.md ("The guides' pictures") is the
// mechanism's description for a person.
//
// - Every run takes it, into the test's output directory, and compares it with the committed one,
//   docs/guides/images/NAME.png: the test fails when that one is missing or stale (`stale()`), so a
//   change to what the app shows fails the guide's test until its pictures are taken again.
// - `just guide-shots` runs the tests that take pictures with SALSA_GUIDE_SHOTS=docs/guides/images:
//   each picture that is missing there or stale is written there, to be committed, and the others
//   are left byte for byte (`writeGuideShot`), so a change retakes only the pictures it changed.
//   SALSA_GUIDE_SHOTS_LOG names a file each written picture's line is added to, which the recipe
//   prints at its end.
// - checks/embed/shots.py fails when a guide names a picture that isn't there, or that no test takes.

import { appendFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { inflateSync } from 'node:zlib';

import { type Locator, type Page, expect, test } from '@playwright/test';

/** Where the guides' pictures are committed. */
export const GUIDE_IMAGES = fileURLToPath(new URL('../../../docs/guides/images/', import.meta.url));

/** A channel that moved by more than this is a pixel that differs: below it is the noise of a
 * font's antialiasing and of video's colour conversion, which change no picture a person reads. */
const CHANNEL_NOISE = 48;
/** A picture is stale when, outside the parts a test names volatile, any WINDOW × WINDOW square
 * of it has more than WINDOW_PIXELS pixels that differ from what the app shows now: a word renamed,
 * a label, an icon, a row. What differs between two runs of an unchanged app is a pixel or two at
 * a time, an edge antialiased otherwise. A share of the
 * whole picture missed every change of text, which is a few tenths of a percent of it. */
export const WINDOW = 16;
export const WINDOW_PIXELS = 16;
/** Or when more than this share of its pixels differ, however spread out (a shift of colour). */
export const STALE_SHARE = 0.005;

/** A part of a picture that changes from run to run: an element (every element a locator
 * matches); `height` pixels down from the top of one, at its width (a terminal's first lines, with
 * a random word in them); the row of one, across the whole picture (a random name, whose width
 * moves what stands after it, and leaves the committed picture's longer name outside its own
 * box); the rest of the row from one's left edge (a random name, with what it moves, but not what
 * stands before it); or a box in the picture's own pixels (a column a list loads into late, with
 * what it pushes down). */
export type Volatile =
  | Locator
  | { readonly top: Locator; readonly height: number }
  | { readonly row: Locator }
  | { readonly after: Locator }
  | Box;

export interface ShotOptions {
  /** Parts of the picture that change from run to run (a clock, an id, a random name): their
   * pixels aren't compared, though the picture shows them. */
  readonly volatile?: readonly Volatile[];
  /** Parts that a random name before them moves along their row (a button after a run's name):
   * though in a volatile part, each is compared with the committed picture where it matches best
   * along the same row, so that a renamed button is still stale (`movedStale`). */
  readonly moving?: readonly Locator[];
}

/** A shot's parts, in the picture's own pixels: those not compared, and those compared wherever
 * they moved along their row. */
export interface Parts {
  readonly masked: readonly Box[];
  readonly moving?: readonly Box[];
}

/** Takes `what`'s screenshot as the guides' picture `name`, and fails when the committed picture
 * is missing or stale (unless SALSA_GUIDE_SHOTS says where to write it instead: `writeGuideShot`). */
export async function guideShot(what: Page | Locator, name: string, options: ShotOptions = {}): Promise<void> {
  if (!/^[a-z0-9-]+\.png$/.test(name)) throw new Error(`a guide's picture is named [a-z0-9-]+.png: ${name}`);
  const dir = test.info().outputDir;
  mkdirSync(dir, { recursive: true });
  const file = path.join(dir, name);
  const { taken, ...parts } = await shot(what, options, file);
  const writing = process.env['SALSA_GUIDE_SHOTS'];
  if (writing) {
    const { written, line } = writeGuideShot(writing, name, taken, parts);
    console.log(`guideShot: ${line}`);
    const log = process.env['SALSA_GUIDE_SHOTS_LOG'];
    if (written && log) appendFileSync(log, `${line}\n`);
    return;
  }
  const committed = path.join(GUIDE_IMAGES, name);
  if (!existsSync(committed)) throw new Error(`docs/guides/images/${name} is missing: \`just guide-shots\` takes it (this run's is ${file})`);
  const why = staleShot(decodePng(readFileSync(committed)), decodePng(taken), parts);
  if (why !== null) {
    throw new Error(`docs/guides/images/${name} is stale: ${why}. \`just guide-shots\` takes it again; this run's is ${file}`);
  }
}

/** What `just guide-shots` does with the picture `name` it took: writes `taken` to `dir` when the
 * picture there is missing, unreadable or stale (`judgeShot`), and otherwise leaves it byte for
 * byte, so that the noise of a run (a pixel antialiased otherwise) rewrites nothing. Says which,
 * in a line: `NAME kept (…)` or `NAME written: WHY`. */
export function writeGuideShot(dir: string, name: string, taken: Uint8Array, parts: Parts): { written: boolean; line: string } {
  const committed = path.join(dir, name);
  const { why, summary } = judgeCommitted(committed, taken, parts);
  if (why === null) return { written: false, line: `${name} kept (${summary})` };
  mkdirSync(dir, { recursive: true });
  writeFileSync(committed, taken);
  return { written: true, line: `${name} written: ${why}` };
}

function judgeCommitted(committed: string, taken: Uint8Array, parts: Parts): { why: string | null; summary: string } {
  if (!existsSync(committed)) return { why: 'it was missing', summary: '' };
  let was: Picture;
  try {
    was = decodePng(readFileSync(committed));
  } catch (e) {
    return { why: `the one there doesn't read (${e instanceof Error ? e.message : String(e)})`, summary: '' };
  }
  return judgeShot(was, decodePng(taken), parts);
}

/** `what`'s screenshot as guideShot takes it (into `file`, if one is given), and the boxes of its
 * volatile parts, in the picture's own pixels (a page's picture is its viewport). */
export async function shot(
  what: Page | Locator,
  options: ShotOptions = {},
  file?: string,
): Promise<{ taken: Buffer; masked: Box[]; moving: Box[] }> {
  const origin = 'screenshot' in what && 'boundingBox' in what ? await (what as Locator).boundingBox() : { x: 0, y: 0 };
  if (origin === null) throw new Error(`guideShot: ${String(what)} isn't shown`);
  const boxes = async (locator: Locator): Promise<Box[]> => {
    // As boundingBox() did for one element: what the test names is there by now, or it is waited for.
    await locator.first().waitFor({ state: 'attached' });
    const all: Box[] = [];
    for (const one of await locator.all()) {
      const b = await one.boundingBox();
      if (b !== null) all.push({ x: b.x - origin.x, y: b.y - origin.y, width: b.width, height: b.height });
    }
    return all;
  };
  const masked: Box[] = [];
  for (const v of options.volatile ?? []) {
    if ('x' in v) {
      masked.push(v);
      continue;
    }
    const locator = 'top' in v ? v.top : 'row' in v ? v.row : 'after' in v ? v.after : v;
    for (const box of await boxes(locator)) {
      if ('top' in v) masked.push({ ...box, height: v.height });
      else if ('row' in v) masked.push({ ...box, x: 0, width: Number.MAX_SAFE_INTEGER });
      else if ('after' in v) masked.push({ ...box, width: Number.MAX_SAFE_INTEGER });
      else masked.push(box);
    }
  }
  const moving: Box[] = [];
  for (const locator of options.moving ?? []) {
    const found = await boxes(locator);
    if (found.length === 0) throw new Error(`guideShot: the moving part ${String(locator)} isn't shown`);
    moving.push(...found);
  }
  const taken = await what.screenshot({ ...(file === undefined ? {} : { path: file }), animations: 'disabled', caret: 'hide' });
  return { taken, masked, moving };
}

/** Why `now` makes `was` stale, with a shot's parts: `stale()` outside the masked ones, then
 * `movedStale()` for each moving one. */
export function staleShot(was: Picture, now: Picture, parts: Parts): string | null {
  const { why, summary } = judgeShot(was, now, parts);
  console.log(`guideShot: ${summary}`);
  return why;
}

/** `staleShot`'s answer, and how the pictures differ, in words. */
export function judgeShot(was: Picture, now: Picture, parts: Parts): { why: string | null; summary: string } {
  const judged = staleness(was, now, parts.masked);
  if (judged.why !== null) return judged;
  for (const box of parts.moving ?? []) {
    const moved = movedStale(was, now, box);
    if (moved !== null) return { why: moved, summary: judged.summary };
  }
  return judged;
}

/** Why the part of `now` in `box` makes `was` stale, or null when `was` shows it, by the
 * WINDOW-square rule, at the same height somewhere along the row: a button that a random name
 * before it moved. */
export function movedStale(was: Picture, now: Picture, box: Box): string | null {
  const b = {
    x: Math.max(0, Math.round(box.x)),
    y: Math.max(0, Math.round(box.y)),
    width: Math.round(box.width),
    height: Math.round(box.height),
  };
  b.width = Math.min(b.width, now.width - b.x, was.width - b.x);
  b.height = Math.min(b.height, now.height - b.y, was.height - b.y);
  if (b.width <= 0 || b.height <= 0) return `the moving part at x ${b.x}, y ${b.y} is outside the picture`;
  const part = crop(now, b);
  let best = { pixels: Number.MAX_SAFE_INTEGER, x: b.x };
  for (let x = 0; x + b.width <= was.width; x++) {
    const d = differences(crop(was, { ...b, x }), part, []);
    if (d.dense.pixels < best.pixels) best = { pixels: d.dense.pixels, x };
    if (d.dense.pixels <= WINDOW_PIXELS && d.share <= STALE_SHARE) return null;
  }
  return `the ${b.width}×${b.height} part at x ${b.x}, y ${b.y} (it moves along its row) matches nowhere along that row: at best, at x ${best.x}, ${best.pixels} pixels of a ${WINDOW}×${WINDOW} square differ (more than ${WINDOW_PIXELS})`;
}

function crop(p: Picture, b: Box): Picture {
  const rgba = new Uint8Array(b.width * b.height * 4);
  for (let y = 0; y < b.height; y++) {
    const from = ((b.y + y) * p.width + b.x) * 4;
    rgba.set(p.rgba.subarray(from, from + b.width * 4), y * b.width * 4);
  }
  return { width: b.width, height: b.height, rgba };
}

/** A picture of `what` is stale once `element`'s text reads `text`, and not once it reads what it
 * did again: a guide's picture is stale when one of the words it shows changes (with a
 * button, a heading, a sentence and a link renamed, a share of the picture's
 * pixels missed every one). The element's first text is changed in place, so the page's own
 * rendering still owns it. */
export async function renameIsStale(what: Page | Locator, element: Locator, text: string, options: ShotOptions = {}): Promise<void> {
  // The element itself: a locator by its text would find it no more once renamed.
  const held = await element.elementHandle();
  const rename = (to: string) =>
    held!.evaluate((e, to) => {
      const walk = document.createTreeWalker(e, NodeFilter.SHOW_TEXT, (n) => ((n.textContent ?? '').trim() ? 1 : 3));
      const node = walk.nextNode();
      if (node === null) throw new Error('no text to rename');
      const was = node.textContent ?? '';
      node.textContent = to;
      return was;
    }, to);
  const before = await shot(what, options);
  const was = await rename(text);
  const renamed = await shot(what, options);
  await rename(was);
  const again = await shot(what, options);
  expect(staleShot(decodePng(before.taken), decodePng(renamed.taken), renamed), `"${was}" renamed "${text}"`).not.toBeNull();
  expect(staleShot(decodePng(before.taken), decodePng(again.taken), again), `"${was}" again`).toBeNull();
}

export interface Box {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

/** A decoded picture: its size, and its pixels as RGBA, rows top to bottom. */
export interface Picture {
  readonly width: number;
  readonly height: number;
  readonly rgba: Uint8Array;
}

/** Why `now` makes `was` stale, or null when it doesn't: another size; or, outside `skip`, a
 * WINDOW-square with more than WINDOW_PIXELS pixels differing by more than CHANNEL_NOISE in a
 * channel, or more than STALE_SHARE of the pixels so differing. */
export function stale(was: Picture, now: Picture, skip: readonly Box[] = []): string | null {
  const { why, summary } = staleness(was, now, skip);
  console.log(`guideShot: ${summary}`);
  return why;
}

/** `stale()`'s answer, and how the pictures differ, in words. */
export function staleness(was: Picture, now: Picture, skip: readonly Box[] = []): { why: string | null; summary: string } {
  if (was.width !== now.width || was.height !== now.height) {
    const why = `it is ${was.width}×${was.height}, and the app now shows ${now.width}×${now.height}`;
    return { why, summary: why };
  }
  const { differ, compared, share, at, dense, side } = differences(was, now, skip);
  const where = differ === 0 ? '' : `, within x ${at.left}–${at.right}, y ${at.top}–${at.bottom}`;
  const densest = `the most in a ${side}×${side} square is ${dense.pixels}, at x ${dense.x}, y ${dense.y}`;
  const summary = `${differ} of ${compared} pixels differ (${(share * 100).toFixed(2)}%${where}); ${densest}`;
  if (dense.pixels > WINDOW_PIXELS) {
    return { summary, why: `${dense.pixels} of the ${side}×${side} pixels at x ${dense.x}, y ${dense.y} differ from what the app shows now (more than ${WINDOW_PIXELS}; ${differ} in all${where})` };
  }
  if (share > STALE_SHARE) {
    return { summary, why: `${(share * 100).toFixed(1)}% of its pixels differ from what the app shows now (more than ${STALE_SHARE * 100}%${where})` };
  }
  return { why: null, summary };
}

/** How two pictures of one size differ outside `skip`: the pixels that differ, their share and
 * where they are, and the WINDOW-square holding the most. */
function differences(was: Picture, now: Picture, skip: readonly Box[]) {
  const { width: w, height: h } = was;
  const skipped = (x: number, y: number) => skip.some((b) => x >= b.x && x < b.x + b.width && y >= b.y && y < b.y + b.height);
  let compared = 0;
  let differ = 0;
  // Where the differing pixels are, to say so.
  const at = { left: w, top: h, right: -1, bottom: -1 };
  // How many differ above and left of each pixel (a summed-area table), to count any square's.
  const sums = new Int32Array((w + 1) * (h + 1));
  for (let y = 0; y < h; y++) {
    for (let x = 0; x < w; x++) {
      let d = 0;
      if (!skipped(x, y)) {
        compared++;
        const o = (y * w + x) * 4;
        for (let c = 0; c < 4; c++) {
          if (Math.abs(was.rgba[o + c]! - now.rgba[o + c]!) > CHANNEL_NOISE) {
            d = 1;
            differ++;
            at.left = Math.min(at.left, x);
            at.top = Math.min(at.top, y);
            at.right = Math.max(at.right, x);
            at.bottom = Math.max(at.bottom, y);
            break;
          }
        }
      }
      sums[(y + 1) * (w + 1) + x + 1] = d + sums[y * (w + 1) + x + 1]! + sums[(y + 1) * (w + 1) + x]! - sums[y * (w + 1) + x]!;
    }
  }
  // The square with the most, and where it is.
  const dense = { pixels: 0, x: 0, y: 0 };
  const side = Math.min(WINDOW, w, h);
  for (let y = 0; y + side <= h; y++) {
    for (let x = 0; x + side <= w; x++) {
      const n = sums[(y + side) * (w + 1) + x + side]! - sums[y * (w + 1) + x + side]! - sums[(y + side) * (w + 1) + x]! + sums[y * (w + 1) + x]!;
      if (n > dense.pixels) Object.assign(dense, { pixels: n, x, y });
    }
  }
  const share = compared === 0 ? 0 : differ / compared;
  return { differ, compared, share, at, dense, side };
}

/** Decodes a PNG of 8-bit greyscale, RGB or RGBA (with or without alpha), not interlaced: what
 * Chromium's screenshots are. */
export function decodePng(png: Uint8Array): Picture {
  const buf = Buffer.from(png);
  if (buf.subarray(0, 8).toString('hex') !== '89504e470d0a1a0a') throw new Error('not a PNG');
  let width = 0;
  let height = 0;
  let type = 0;
  const data: Buffer[] = [];
  for (let at = 8; at < buf.length; ) {
    const length = buf.readUInt32BE(at);
    const kind = buf.subarray(at + 4, at + 8).toString('latin1');
    const body = buf.subarray(at + 8, at + 8 + length);
    if (kind === 'IHDR') {
      width = body.readUInt32BE(0);
      height = body.readUInt32BE(4);
      const depth = body[8];
      type = body[9]!;
      if (depth !== 8 || ![0, 2, 4, 6].includes(type) || body[12] !== 0) {
        throw new Error(`a PNG of depth ${depth}, colour type ${type}, interlace ${body[12]} isn't one guideShot reads`);
      }
    } else if (kind === 'IDAT') {
      data.push(body);
    } else if (kind === 'IEND') {
      break;
    }
    at += 12 + length;
  }
  const channels = { 0: 1, 2: 3, 4: 2, 6: 4 }[type as 0 | 2 | 4 | 6];
  const raw = inflateSync(Buffer.concat(data));
  const stride = width * channels;
  const rows = new Uint8Array(height * stride);
  for (let y = 0; y < height; y++) {
    const filter = raw[y * (stride + 1)];
    const line = raw.subarray(y * (stride + 1) + 1, (y + 1) * (stride + 1));
    for (let i = 0; i < stride; i++) {
      const a = i >= channels ? rows[y * stride + i - channels]! : 0;
      const b = y > 0 ? rows[(y - 1) * stride + i]! : 0;
      const c = i >= channels && y > 0 ? rows[(y - 1) * stride + i - channels]! : 0;
      let v = line[i]!;
      if (filter === 1) v += a;
      else if (filter === 2) v += b;
      else if (filter === 3) v += (a + b) >> 1;
      else if (filter === 4) {
        const p = a + b - c;
        const pa = Math.abs(p - a);
        const pb = Math.abs(p - b);
        const pc = Math.abs(p - c);
        v += pa <= pb && pa <= pc ? a : pb <= pc ? b : c;
      } else if (filter !== 0) throw new Error(`a PNG row filter ${filter}`);
      rows[y * stride + i] = v & 0xff;
    }
  }
  const rgba = new Uint8Array(width * height * 4);
  for (let p = 0; p < width * height; p++) {
    const s = p * channels;
    const grey = channels <= 2;
    rgba[p * 4] = rows[s]!;
    rgba[p * 4 + 1] = grey ? rows[s]! : rows[s + 1]!;
    rgba[p * 4 + 2] = grey ? rows[s]! : rows[s + 2]!;
    rgba[p * 4 + 3] = channels === 4 ? rows[s + 3]! : channels === 2 ? rows[s + 1]! : 255;
  }
  return { width, height, rgba };
}
