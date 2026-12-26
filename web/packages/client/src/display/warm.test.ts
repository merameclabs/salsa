import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import zlib from 'node:zlib';

import { CODEC_PLANAR, decodeDisplay, encodeDisplay } from '../swp/index.ts';
import { Decoders, initSync } from './codecs/salsa_codecs.js';
import { Unpacker } from './unpack.ts';
import { TURN_MS, WARM_AFTER_MS, WARM_MS, WARM_STREAM, warmPass, warmStream, warmUp } from './warm.ts';

// The codecs as the page loads them (`npm run build` makes them).
initSync({ module: new WebAssembly.Module(readFileSync(new URL('./codecs/salsa_codecs_bg.wasm', import.meta.url))) });

const SIDE = 64;

/** The stream's six tiles, as R, G, B planes of 64 × 64 values. */
function tiles(): Uint8Array[][] {
  let seed = 20261225;
  const random = (): number => (seed = (Math.imul(seed, 1103515245) + 12345) >>> 0) >>> 16;
  const tile = (pixel: (x: number, y: number) => [number, number, number]): Uint8Array[] => {
    const planes = [0, 1, 2].map(() => new Uint8Array(SIDE * SIDE));
    for (let y = 0; y < SIDE; y++) {
      for (let x = 0; x < SIDE; x++) pixel(x, y).forEach((v, c) => (planes[c]![y * SIDE + x] = v));
    }
    return planes;
  };
  // A wallpaper's gradient under a line that leans.
  const gradient = tile((x, y) => ((x + (y >> 3)) % 23 < 2 ? [70, 110, 150] : [10 + (y >> 1), 60 + (y >> 2), 90 + (x >> 4)]));
  // Text: rows of small marks on a dark ground.
  const marks = Array.from({ length: SIDE * SIDE }, (_, i) => (((i / SIDE) | 0) % 16 > 11 && random() % 7 === 0 ? 200 + (random() % 8) * 7 : 0));
  const text = tile((x, y) => {
    const v = marks[y * SIDE + (x & ~1)]!;
    return v === 0 ? [28, 28, 38] : [v, v, v - 20];
  });
  // A flat panel with an edge.
  const panel = tile((x, y) => (y === 20 || x === 40 ? [90, 90, 96] : y < 20 ? [233, 233, 237] : [246, 246, 246]));
  // A corner of a photograph, on white.
  const noise = tile((x, y) => (x < 12 && y < 8 ? [random() & 255, random() & 255, random() & 255] : [255, 255, 255]));
  // The first two again, with a change: what a redrawn window sends.
  const again = (planes: Uint8Array[]): Uint8Array[] =>
    planes.map((p) => {
      const q = p.slice();
      for (let i = 20 * SIDE; i < 26 * SIDE; i++) q[i] = 255 - q[i]!;
      return q;
    });
  return [gradient, text, panel, noise, again(gradient), again(text)];
}

/** A plane as RDP 6.0 writes it (MS-RDPEGDI 2.2.2.5.1): each line's deltas from the line above,
 * in segments of raw values and a run of the last. */
function plane(values: Uint8Array, out: number[]): void {
  const line = new Uint8Array(SIDE);
  for (let y = 0; y < SIDE; y++) {
    for (let x = 0; x < SIDE; x++) {
      const v = values[y * SIDE + x]!;
      const d = y === 0 ? 0 : (v - values[(y - 1) * SIDE + x]!) & 255;
      line[x] = y === 0 ? v : d < 128 ? d << 1 : ((255 - d) << 1) + 1;
    }
    let x = 0;
    let last = 0;
    while (x < SIDE) {
      // Raw values until a run of three or more of the last begins, 15 at most.
      const runAt = (at: number, value: number): number => {
        let n = 0;
        while (at + n < SIDE && line[at + n] === value && n < 47) n++;
        return n;
      };
      let raw = 0;
      while (raw < 15 && x + raw < SIDE && runAt(x + raw, raw === 0 ? last : line[x + raw - 1]!) < 3) raw++;
      let run = runAt(x + raw, raw === 0 ? last : line[x + raw - 1]!);
      if (run < 3) run = 0;
      if (run >= 16) {
        if (raw > 0) out.push(raw << 4, ...line.subarray(x, x + raw));
        out.push(run >= 32 ? ((run - 32) << 4) | 2 : ((run - 16) << 4) | 1);
      } else {
        out.push((raw << 4) | run, ...line.subarray(x, x + raw));
      }
      if (raw > 0) last = line[x + raw - 1]!;
      x += raw + run;
    }
  }
}

/** The tiles' `Codec` messages: run-length planes of R, G and B, with no alpha plane. */
function messages(): Uint8Array[] {
  return tiles().map((planes, i) => {
    const payload = [0x30];
    for (const p of planes) plane(p, payload);
    return encodeDisplay({ type: 'Codec', surface: 1, codec: CODEC_PLANAR, x: (i % 3) * SIDE, y: ((i / 3) | 0) * SIDE, width: SIDE, height: SIDE, payload: Uint8Array.from(payload) });
  });
}

test("the warm-up's stream is its six tiles, packed as the edge packs", async () => {
  const want = messages();
  const tileSet = tiles();
  if (process.env.WARM_WRITE !== undefined) {
    // A tile changed: the stream again, to put in warm.ts.
    const z = zlib.createZstdCompress({ params: { [zlib.constants.ZSTD_c_compressionLevel]: 3, [zlib.constants.ZSTD_c_windowLog]: 18 } });
    const chunks: Buffer[] = [];
    z.on('data', (c: Buffer) => chunks.push(c));
    const lines: string[] = [];
    for (const m of want) {
      chunks.length = 0;
      z.write(m);
      await new Promise<void>((resolve) => z.flush(zlib.constants.ZSTD_e_flush, () => resolve()));
      lines.push(`  '${Buffer.from(encodeDisplay({ type: 'Packed', data: new Uint8Array(Buffer.concat(chunks)) })).toString('base64')}',`);
    }
    console.log(`export const WARM_STREAM: readonly string[] = [\n${lines.join('\n')}\n];`);
  }
  const stream = warmStream();
  assert.equal(stream.length, want.length);
  const unpacker = new Unpacker();
  const decoders = new Decoders();
  stream.forEach((packed, i) => {
    const message = unpacker.unpack(packed);
    assert.deepEqual(message, want[i], `tile ${i}`);
    const m = decodeDisplay(message);
    assert.ok(m.type === 'Codec');
    // And the tile is the picture it was made from.
    const rgba = decoders.decode(m.codec, m.width, m.height, m.payload);
    const [r, g, b] = tileSet[i]!;
    for (let p = 0; p < SIDE * SIDE; p++) assert.deepEqual([...rgba.subarray(p * 4, p * 4 + 4)], [r![p], g![p], b![p], 255], `tile ${i}, pixel ${p}`);
  });
  assert.equal(warmPass(stream, decoders), want.length * SIDE * SIDE * 4);
  decoders.free();
  // Small: it is in the display worker's file.
  assert.ok(WARM_STREAM.join('').length < 3000, `${WARM_STREAM.join('').length} characters`);
});

test('a warm-up waits, takes turns until its time is spent, and ends when the attachment begins', () => {
  // A clock that each reading moves on by a quarter of a ms: a turn is eight passes or so.
  let clock = 0;
  const now = (): number => (clock += 0.25);
  const queued: (() => void)[] = [];
  const waits: number[] = [];
  const later = (turn: () => void, ms: number): void => {
    queued.push(turn);
    waits.push(ms);
  };

  warmUp(() => false, later, now);
  let turns = 0;
  while (queued.length > 0) {
    assert.equal(queued.length, 1);
    queued.shift()!();
    turns += 1;
  }
  // The first turn waits for the open's own work, and each one after only gives the thread back.
  assert.deepEqual(waits, [WARM_AFTER_MS, ...Array.from({ length: turns - 1 }, () => 0)]);
  // Each turn runs just past TURN_MS, and the turns stop once WARM_MS are spent.
  assert.ok(turns >= Math.floor(WARM_MS / (TURN_MS + 1)) && turns <= WARM_MS / TURN_MS, `${turns} turns`);

  // The attachment begins after two turns: the third does nothing, and asks for no other.
  let begun = false;
  warmUp(() => begun, later, now);
  queued.shift()!();
  queued.shift()!();
  begun = true;
  queued.shift()!();
  assert.equal(queued.length, 0);
});
