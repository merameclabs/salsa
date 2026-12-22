import assert from 'node:assert/strict';
import { test } from 'node:test';

import { jpegHeader } from './jpeg.ts';

/** A JPEG's start: SOI, an APP0 and a DQT, then a frame header `sof` of `precision` bits, then a
 * scan's marker. */
function jpegStart(sof: number, precision: number, width: number, height: number, components: number): Uint8Array {
  const j = [0xff, 0xd8, 0xff, 0xe0, 0, 4, 0x4a, 0x46];
  j.push(0xff, 0xff, 0xdb, 0, 3, 0);
  const len = 8 + 3 * components;
  j.push(0xff, sof, len >> 8, len & 0xff, precision, height >> 8, height & 0xff, width >> 8, width & 0xff, components);
  for (let c = 1; c <= components; c++) j.push(c, 0x11, 0);
  j.push(0xff, 0xda);
  return Uint8Array.from(j);
}

// The same cases as salsa-proto's `swp_jpeg_roundtrips_and_its_header_is_checked`: the browser
// refuses what salsa frame and the adapter refuse.
test("a JPEG's frame header is SOF0 to SOF2 of 8 bits with 1 or 3 components", () => {
  for (const [sof, components] of [
    [0xc0, 3],
    [0xc1, 1],
    [0xc2, 3],
  ] as const) {
    assert.deepEqual(jpegHeader(jpegStart(sof, 8, 640, 2, components)), { width: 640, height: 2, components });
  }
  const ok = jpegStart(0xc0, 8, 64, 48, 3);
  const noFrame = Uint8Array.from([...ok.subarray(0, 14), 0xff, 0xda, 0, 2]);
  const shortLength = Uint8Array.from([...ok.subarray(0, 2), 0xff, 0xe0, 0, 1, 0]);
  const cases: [string, Uint8Array][] = [
    ['no SOI', ok.subarray(2)],
    ['lossless', jpegStart(0xc3, 8, 64, 48, 3)],
    ['arithmetic', jpegStart(0xc9, 8, 64, 48, 3)],
    ['hierarchical', jpegStart(0xc5, 8, 64, 48, 3)],
    ['12 bits', jpegStart(0xc1, 12, 64, 48, 3)],
    ['CMYK', jpegStart(0xc0, 8, 64, 48, 4)],
    ['no components', jpegStart(0xc0, 8, 64, 48, 0)],
    ["a DNL's height", jpegStart(0xc0, 8, 64, 0, 3)],
    ['too wide', jpegStart(0xc0, 8, 8193, 48, 3)],
    ['cut short', ok.subarray(0, 20)],
    ['a scan before the frame', noFrame],
    ['a length under 2', shortLength],
    ['nothing', new Uint8Array()],
  ];
  for (const [what, bad] of cases) assert.equal(jpegHeader(bad), null, what);
});
