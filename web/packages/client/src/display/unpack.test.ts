import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import zlib from 'node:zlib';

import { CODEC_CLEARCODEC, decodeDisplay, encodeDisplay } from '../swp/index.ts';
import { initSync } from './codecs/salsa_codecs.js';
import { MAX_MESSAGE, UnpackError, Unpacker, isPacked, streamWindow } from './unpack.ts';

// The codecs as the page loads them (`npm run build` makes them), which hold the decoder.
initSync({ module: new WebAssembly.Module(readFileSync(new URL('./codecs/salsa_codecs_bg.wasm', import.meta.url))) });

/** The edge's side, as `pack.rs` makes it: one zstd stream, flushed at each message, wrapped in
 * a `Packed`. */
async function packer(windowLog = 18): Promise<(message: Uint8Array) => Promise<Uint8Array>> {
  const z = zlib.createZstdCompress({
    params: { [zlib.constants.ZSTD_c_compressionLevel]: 3, [zlib.constants.ZSTD_c_windowLog]: windowLog },
  });
  const chunks: Buffer[] = [];
  z.on('data', (c: Buffer) => chunks.push(c));
  return async (message) => {
    chunks.length = 0;
    z.write(message);
    await new Promise<void>((resolve) => z.flush(zlib.constants.ZSTD_e_flush, () => resolve()));
    return encodeDisplay({ type: 'Packed', data: new Uint8Array(Buffer.concat(chunks)) });
  };
}

function codec(payload: Uint8Array): Uint8Array {
  return encodeDisplay({ type: 'Codec', surface: 1, codec: CODEC_CLEARCODEC, x: 0, y: 0, width: 64, height: 64, payload });
}

test('each Packed unpacks to exactly its message as it comes, and a repeat costs a few bytes', async () => {
  const pack = await packer();
  const unpacker = new Unpacker();
  const tile = Uint8Array.from({ length: 4000 }, (_, i) => (i * 7) % 251);
  const messages = [codec(tile), codec(new Uint8Array([1])), codec(tile.slice().reverse()), codec(tile)];
  const sizes: number[] = [];
  for (const m of messages) {
    const packed = await pack(m);
    assert.ok(isPacked(packed));
    assert.deepEqual(unpacker.unpack(packed), m);
    sizes.push(packed.length);
  }
  assert.ok(sizes[3]! < 40, `the repeated tile packed to ${sizes[3]} bytes`);
  assert.equal(isPacked(messages[0]!), false);
});

test("a new attachment's stream needs a new Unpacker: the old one refuses its header", async () => {
  const first = await packer();
  const unpacker = new Unpacker();
  unpacker.unpack(await first(codec(new Uint8Array(100).fill(3))));
  // The edge started a new stream; a page that kept its decoder can't read it.
  const second = await packer();
  const fresh = await second(codec(new Uint8Array(100).fill(4)));
  assert.throws(() => unpacker.unpack(fresh), UnpackError);
  assert.deepEqual(new Unpacker().unpack(fresh), codec(new Uint8Array(100).fill(4)));
});

test('a stream whose window is over 2 MiB, or that is no zstd frame, is refused', async () => {
  const wide = await packer(22);
  const packed = await wide(codec(new Uint8Array(100).fill(5)));
  const data = packed.subarray(3);
  assert.equal(streamWindow(data), 4 * 1024 * 1024);
  assert.throws(() => new Unpacker().unpack(packed), /window is 4194304 bytes/);
  // 2 MiB is the most: the stream of a `Packed` of many has it.
  const most = await (await packer(21))(codec(new Uint8Array(100).fill(5)));
  assert.equal(streamWindow(most.subarray(3)), 2 * 1024 * 1024);
  assert.deepEqual(new Unpacker().unpack(most), codec(new Uint8Array(100).fill(5)));
  const junk = encodeDisplay({ type: 'Packed', data: new Uint8Array([1, 2, 3, 4, 5, 6, 7, 8]) });
  assert.throws(() => new Unpacker().unpack(junk), /doesn't start with a zstd frame/);
  // A single-segment frame (a whole frame with its size, as zstd-raw's) isn't a stream.
  const whole = encodeDisplay({ type: 'Packed', data: new Uint8Array(zlib.zstdCompressSync(Buffer.from('abc'))) });
  assert.throws(() => new Unpacker().unpack(whole), /doesn't start with a zstd frame/);
  // A Packed whose data gives nothing yet isn't a whole message.
  const pack = await packer();
  const ok = await pack(codec(new Uint8Array(50).fill(6)));
  const unpacker = new Unpacker();
  unpacker.unpack(ok);
  assert.throws(() => unpacker.unpack(encodeDisplay({ type: 'Packed', data: new Uint8Array([0]) })), UnpackError);
});

test('a full-screen update of small tiles and one of large payloads unpack, past the window many times over', async () => {
  const pack = await packer();
  const unpacker = new Unpacker();
  let seed = 7;
  const next = (): number => (seed = (seed * 1103515245 + 12345) >>> 0) >>> 16;
  // Tiles that repeat each other in part, as a desktop's do: 4 MB of them, 16 windows' worth.
  const tiles: Uint8Array[] = [];
  for (let i = 0; i < 1000; i++) {
    const tile = Uint8Array.from({ length: 4096 }, () => (next() % 5 === 0 ? next() & 255 : 0));
    if (i > 8 && i % 3 === 0) tile.set(tiles[i - 1 - (next() % 8)]!.subarray(0, 2048), 1024);
    tiles.push(tile);
  }
  for (const tile of tiles) assert.deepEqual(unpacker.unpack(await pack(codec(tile))), codec(tile));
  // Payloads of several blocks each (a block holds 128 KiB), noise and its repeat.
  const noise = Uint8Array.from({ length: 300_000 }, () => next() & 255);
  for (const payload of [noise, noise, new Uint8Array(900_000), noise.subarray(1000, 250_000)]) {
    assert.deepEqual(unpacker.unpack(await pack(codec(payload))), codec(payload));
  }
  // Ended, it is a new stream's: the old one's next bytes aren't a frame's start.
  const more = await pack(codec(tiles[0]!));
  unpacker.end();
  assert.throws(() => unpacker.unpack(more), /doesn't start with a zstd frame/);
});

test('a Packed that gives more than a message may hold, or stops inside a block, is refused', async () => {
  const pack = await packer();
  const unpacker = new Unpacker();
  unpacker.unpack(await pack(codec(new Uint8Array(100).fill(1))));
  // Zeros pack to almost nothing: the limit is on what comes out.
  const over = await pack(codec(new Uint8Array(MAX_MESSAGE)));
  assert.ok(over.length < 1000, `${over.length} bytes`);
  assert.throws(() => unpacker.unpack(over), /over its size/);

  const cut = await packer();
  const whole = await cut(codec(Uint8Array.from({ length: 5000 }, (_, i) => (i * 31) % 253)));
  const packed = decodeDisplay(whole);
  assert.ok(packed.type === 'Packed');
  assert.throws(() => new Unpacker().unpack(encodeDisplay({ type: 'Packed', data: packed.data.subarray(0, packed.data.length - 9) })), /doesn't unpack/);
});

test('a Packed that carries another Packed is refused', async () => {
  const pack = await packer();
  const outer = await pack(encodeDisplay({ type: 'Packed', data: Uint8Array.from({ length: 40 }, (_, i) => i) }));
  assert.throws(() => new Unpacker().unpack(outer), /inside another/);
});

test('a Packed of many unpacks to each message, and one that miscounts or nests is refused', async () => {
  const pack = await packer(21);
  const many = async (messages: Uint8Array[], count = messages.length): Promise<Uint8Array> => {
    const all = new Uint8Array(messages.reduce((n, m) => n + 4 + m.length, 0));
    let at = 0;
    for (const m of messages) {
      new DataView(all.buffer).setUint32(at, m.length, true);
      all.set(m, at + 4);
      at += 4 + m.length;
    }
    const packed = decodeDisplay(await pack(all));
    assert.ok(packed.type === 'Packed');
    return encodeDisplay({ type: 'Packed', data: packed.data, count });
  };
  const tiles = [1, 2, 3].map((n) => codec(Uint8Array.from({ length: 600 }, (_, i) => (i * n * 31) % 251)));
  const unpacker = new Unpacker();
  assert.deepEqual(unpacker.unpackAll(await many(tiles)), tiles);
  // One by itself, in the same stream, with no count.
  assert.deepEqual(unpacker.unpackAll(await pack(tiles[1]!)), [tiles[1]]);
  assert.deepEqual(unpacker.unpackAll(await many([tiles[2]!])), [tiles[2]]);
  // It says three and holds two; a length that runs past the end; a Packed inside.
  assert.throws(() => new Unpacker().unpackAll(encodeDisplay({ type: 'Packed', data: new Uint8Array([1]), count: 0 })), /invalid_value/);
  const fresh = async (make: (pack: (m: Uint8Array) => Promise<Uint8Array>) => Promise<Uint8Array>): Promise<Uint8Array> => make(await packer(21));
  const miscounted = await fresh(async (pack) => {
    const all = new Uint8Array(8 + tiles[0]!.length + tiles[1]!.length);
    new DataView(all.buffer).setUint32(0, tiles[0]!.length, true);
    all.set(tiles[0]!, 4);
    new DataView(all.buffer).setUint32(4 + tiles[0]!.length, tiles[1]!.length, true);
    all.set(tiles[1]!, 8 + tiles[0]!.length);
    const packed = decodeDisplay(await pack(all));
    assert.ok(packed.type === 'Packed');
    return encodeDisplay({ type: 'Packed', data: packed.data, count: 3 });
  });
  assert.throws(() => new Unpacker().unpackAll(miscounted), /2 messages that says 3/);
  const short = await fresh(async (pack) => {
    const all = new Uint8Array(4 + 10);
    new DataView(all.buffer).setUint32(0, 500, true);
    const packed = decodeDisplay(await pack(all));
    assert.ok(packed.type === 'Packed');
    return encodeDisplay({ type: 'Packed', data: packed.data, count: 1 });
  });
  assert.throws(() => new Unpacker().unpackAll(short), /cut short/);
  const nested = await fresh(async (pack) => {
    const inner = encodeDisplay({ type: 'Packed', data: Uint8Array.from({ length: 40 }, (_, i) => i) });
    const all = new Uint8Array(4 + inner.length);
    new DataView(all.buffer).setUint32(0, inner.length, true);
    all.set(inner, 4);
    const packed = decodeDisplay(await pack(all));
    assert.ok(packed.type === 'Packed');
    return encodeDisplay({ type: 'Packed', data: packed.data, count: 1 });
  });
  assert.throws(() => new Unpacker().unpackAll(nested), /inside another/);
});
