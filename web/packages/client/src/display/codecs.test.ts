// The WASM codecs as the page loads them:
// web/packages/client/src/display/codecs/, which
// `npm run build` (00.web.build) makes, run in Node.

import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';

import { Decoders, ProgressiveTiles, avc_views, initSync, progressive_split } from './codecs/salsa_codecs.js';
import { unpackViews } from './h264.ts';
import { type Tile, drawTiles, unpackParts, unpackTiles } from './tiles.ts';

const testdata = (name: string): Uint8Array =>
  new Uint8Array(readFileSync(new URL(`../../../../../testdata/${name}`, import.meta.url)));

initSync({
  module: new WebAssembly.Module(
    readFileSync(new URL('./codecs/salsa_codecs_bg.wasm', import.meta.url)),
  ),
});

/** One of IronRDP's WireToSurface1 captures from Windows: its rect and its ClearCodec payload. */
function windowsPayload(name: string): { rect: [number, number, number, number]; payload: Uint8Array } {
  const pdu = testdata(`rdp/gfx/haven/${name}.bin`);
  const view = new DataView(pdu.buffer, pdu.byteOffset, pdu.byteLength);
  const le16 = (i: number): number => view.getUint16(i, true);
  assert.deepEqual([le16(0), le16(10)], [1, 8], `${name}: a ClearCodec PDU`);
  const [left, top, right, bottom] = [le16(13), le16(15), le16(17), le16(19)];
  return { rect: [left, top, right - left, bottom - top], payload: pdu.subarray(25) };
}

function rgbSha256(rgba: Uint8Array): string {
  const rgb = new Uint8Array((rgba.length / 4) * 3);
  for (let i = 0, j = 0; i < rgba.length; i += 4, j += 3) rgb.set(rgba.subarray(i, i + 3), j);
  return createHash('sha256').update(rgb).digest('hex');
}

test("the WASM codecs decode Windows' ClearCodec payloads as salsa frame does", () => {
  const [w, h] = [1280, 800];
  const surface = new Uint8Array(w * h * 4);
  for (let i = 3; i < surface.length; i += 4) surface[i] = 255;
  const decoders = new Decoders();
  for (const name of [
    'wts1_64x32_taskbar_strip',
    'wts1_64x64_clearcodec_tile',
    'wts1_576x128_nscodec_subregion',
  ]) {
    const { rect, payload } = windowsPayload(name);
    const [x, y, rw, rh] = rect;
    const pixels = decoders.decode(4, rw, rh, payload);
    assert.equal(pixels.length, rw * rh * 4);
    for (let r = 0; r < rh; r++) {
      surface.set(pixels.subarray(r * rw * 4, (r + 1) * rw * 4), ((y + r) * w + x) * 4);
    }
  }
  decoders.free();
  // windows-clearcodec.sgfx's picture (testdata/rdp/gfx/README.md).
  assert.equal(
    rgbSha256(surface),
    '03ab3e3927b9610e2b3586f4795479af616d1305fc6fdf3741d1704d5dbc3090',
  );
  // And it refuses what salsa frame refuses: the 8 × 4 payload alone.
  const micro = windowsPayload('wts1_8x4_micro_tile');
  assert.throws(() => new Decoders().decode(4, micro.rect[2], micro.rect[3], micro.payload));
});

/** Tiles by place, for comparing: [x, y] → its rects and pixels. */
function byPlace(tiles: Tile[]): Map<string, Tile> {
  return new Map(tiles.map((t) => [`${t.x},${t.y}`, t]));
}

test("a Progressive payload split across three decoders gives one decoder's tiles", () => {
  const payload = testdata('rdp/gfx/shadow-progressive-first.bin');
  const [w, h] = [320, 200];
  const one = new ProgressiveTiles();
  one.begin_frame();
  const whole = unpackTiles(one.decode(1, w, h, payload));
  one.end_frame();
  assert.ok(whole.length >= 10, `${whole.length} tiles`);

  const parts = unpackParts(progressive_split(payload, 3));
  assert.equal(parts.length, 3);
  const pool = parts.map(() => new ProgressiveTiles());
  const split: Tile[] = [];
  parts.forEach((part, k) => {
    const tiles = pool[k]!;
    tiles.begin_frame();
    const decoded = unpackTiles(tiles.decode(1, w, h, part));
    tiles.end_frame();
    for (const t of decoded) assert.equal((t.x + t.y) % 3, k, `tile ${t.x},${t.y} in part ${k}`);
    split.push(...decoded);
  });
  const a = byPlace(whole);
  const b = byPlace(split);
  assert.deepEqual([...b.keys()].sort(), [...a.keys()].sort());
  for (const [place, t] of a) {
    const u = b.get(place)!;
    assert.deepEqual(u.rects, t.rects, `tile ${place}'s rects`);
    assert.ok(Buffer.from(u.pixels).equals(Buffer.from(t.pixels)), `tile ${place}'s pixels`);
  }
  // Drawn, they make the same surface.
  const draw = (tiles: Tile[]): Uint8Array => {
    const s = new Uint8Array(w * h * 4);
    drawTiles(tiles, s, w);
    return s;
  };
  assert.equal(rgbSha256(draw(split)), rgbSha256(draw(whole)));
  // A split that fails: a payload cut short, and parts out of range.
  assert.throws(() => progressive_split(payload.subarray(0, 40), 3));
  assert.throws(() => progressive_split(payload, 0));
  assert.throws(() => progressive_split(payload, 9));
});

/** An AVC420 bitmap stream of `au`, with region rects (left, top, right, bottom). */
function avc420Stream(rects: [number, number, number, number][], au: Uint8Array): Uint8Array {
  const out = new Uint8Array(4 + rects.length * 10 + au.length);
  const view = new DataView(out.buffer);
  view.setUint32(0, rects.length, true);
  rects.forEach((r, i) => r.forEach((v, j) => view.setUint16(4 + i * 8 + j * 2, v, true)));
  out.fill(22, 4 + rects.length * 8, 4 + rects.length * 10);
  out.set(au, 4 + rects.length * 10);
  return out;
}

const hex = (s: string): Uint8Array => Uint8Array.from(s.match(/../g)!.map((b) => parseInt(b, 16)));
/** An encoder's SPSs and PPS, and slices (only their NAL type is read). */
const SPS_1024 = hex('6742c01f8c68040061a01e1108d4');
const SPS_1080 = hex('6742c0288c680780227e5807844235');
const PPS = hex('68ce3c80');
const accessUnit = (...nals: Uint8Array[]): Uint8Array =>
  Uint8Array.from(nals.flatMap((n) => [0, 0, 0, 1, ...n]));

test('avc_views gives each view\'s regions, key flag, codec and picture size', () => {
  const idr = accessUnit(SPS_1024, PPS, hex('65888421'));
  const p = accessUnit(hex('419a0204'));
  // AVC420: one main view.
  const [main] = unpackViews(avc_views(7, 1024, 768, avc420Stream([[0, 0, 1024, 768], [64, 64, 128, 96]], idr)));
  assert.deepEqual(
    { main: main!.main, key: main!.key, sps: main!.sps, pps: main!.pps, rects: main!.rects },
    { main: true, key: true, sps: true, pps: true, rects: [[0, 0, 1024, 768], [64, 64, 128, 96]] },
  );
  assert.equal(main!.codec, 'avc1.42c01f');
  assert.deepEqual(main!.picture, [1024, 768]);
  assert.deepEqual([...main!.data], [...idr]);
  // AVC444 and AVC444v2 at LC 0: the main view, then the auxiliary one; a P-slice has no SPS.
  const mainStream = avc420Stream([[0, 0, 16, 16]], idr);
  const auxStream = avc420Stream([[16, 16, 32, 32]], p);
  const lc0 = new Uint8Array(4 + mainStream.length + auxStream.length);
  new DataView(lc0.buffer).setUint32(0, mainStream.length, true);
  lc0.set(mainStream, 4);
  lc0.set(auxStream, 4 + mainStream.length);
  for (const codec of [8, 9]) {
    const views = unpackViews(avc_views(codec, 1024, 768, lc0));
    assert.deepEqual(
      views.map((v) => [v.main, v.key, v.codec, v.picture, v.rects]),
      [
        [true, true, 'avc1.42c01f', [1024, 768], [[0, 0, 16, 16]]],
        [false, false, null, null, [[16, 16, 32, 32]]],
      ],
    );
    assert.deepEqual([...views[1]!.data], [...p]);
  }
  // 1920 × 1080: 120 × 68 macroblocks, cropped.
  const [hd] = unpackViews(avc_views(7, 1920, 1080, avc420Stream([[0, 0, 1920, 1080]], accessUnit(SPS_1080, PPS, hex('65888421')))));
  assert.equal(hd!.codec, 'avc1.42c028');
  assert.deepEqual(hd!.picture, [1920, 1080]);
  // What breaks rule 6 throws: a rect outside the surface, an SPS of another size, NAL type 20,
  // and a codec that isn't an avc one.
  assert.throws(() => avc_views(7, 1024, 768, avc420Stream([[0, 0, 1025, 768]], idr)), /region rect/);
  assert.throws(() => avc_views(7, 1920, 1080, avc420Stream([[0, 0, 16, 16]], idr)), /macroblocks/);
  assert.throws(() => avc_views(7, 1024, 768, avc420Stream([[0, 0, 16, 16]], accessUnit(hex('7410'), hex('65888421')))), /type 20/);
  assert.throws(() => avc_views(5, 1024, 768, avc420Stream([[0, 0, 16, 16]], idr)));
});
