// The WASM codecs' packed outputs (crates/salsa-codecs): Progressive's split
// parts, and a ProgressiveTiles decode's tiles. Pure, with no DOM, so node --test runs it.

/** A tile's side, in pixels. */
export const TILE = 64;
/** A tile's RGBA bytes. */
export const TILE_BYTES = TILE * TILE * 4;

/** One decoded Progressive tile: its rects in surface pixels (left, top, right, bottom; right and
 * bottom exclusive, clipped to the tile and the surface), and its 64 × 64 RGBA pixels. */
export interface Tile {
  x: number;
  y: number;
  rects: [number, number, number, number][];
  pixels: Uint8Array;
}

/** `progressive_split`'s parts, or any records packed alike (`what` names one in an error): each
 * a u32 LE length, then the bytes. */
export function unpackParts(packed: Uint8Array, what = 'a split part'): Uint8Array[] {
  const view = new DataView(packed.buffer, packed.byteOffset, packed.byteLength);
  const parts: Uint8Array[] = [];
  let at = 0;
  while (at < packed.length) {
    if (at + 4 > packed.length) throw new Error(`${what} cut short`);
    const len = view.getUint32(at, true);
    at += 4;
    if (at + len > packed.length) throw new Error(`${what} cut short`);
    parts.push(packed.subarray(at, at + len));
    at += len;
  }
  return parts;
}

/** `ProgressiveTiles.decode`'s tiles: x_idx, y_idx and a count n (u16 LE each), n rects (4 u16 LE
 * each), then the tile's RGBA bytes. */
export function unpackTiles(packed: Uint8Array): Tile[] {
  const view = new DataView(packed.buffer, packed.byteOffset, packed.byteLength);
  const tiles: Tile[] = [];
  let at = 0;
  while (at < packed.length) {
    if (at + 6 > packed.length) throw new Error('a tile cut short');
    const x = view.getUint16(at, true);
    const y = view.getUint16(at + 2, true);
    const n = view.getUint16(at + 4, true);
    at += 6;
    if (at + n * 8 + TILE_BYTES > packed.length) throw new Error('a tile cut short');
    const rects: Tile['rects'] = [];
    for (let i = 0; i < n; i++, at += 8) {
      rects.push([
        view.getUint16(at, true),
        view.getUint16(at + 2, true),
        view.getUint16(at + 4, true),
        view.getUint16(at + 6, true),
      ]);
    }
    tiles.push({ x, y, rects, pixels: packed.subarray(at, at + TILE_BYTES) });
    at += TILE_BYTES;
  }
  return tiles;
}

/** Draws tiles onto a `width`-wide RGBA surface, as salsa frame draws them. */
export function drawTiles(tiles: Tile[], surface: Uint8Array, width: number): void {
  for (const t of tiles) {
    const tx = t.x * TILE;
    const ty = t.y * TILE;
    for (const [x0, y0, x1, y1] of t.rects) {
      for (let y = y0; y < y1; y++) {
        const from = ((y - ty) * TILE + (x0 - tx)) * 4;
        surface.set(t.pixels.subarray(from, from + (x1 - x0) * 4), (y * width + x0) * 4);
      }
    }
  }
}
