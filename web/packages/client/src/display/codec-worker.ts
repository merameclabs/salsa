// A Progressive pool worker (display-and-media.md §8.2): it owns the tiles
// whose (x_idx + y_idx) % pool is its index, with a `ProgressiveTiles` of the WASM codecs that is
// new at each Epoch. The page makes it at load, through its Trusted Types policy, and gives it a
// port to the display worker, which posts it the compiled module, each frame's edges and each of
// its payload parts, transferred. It answers each part with its tiles, transferred, in order. No
// SharedArrayBuffer: every buffer moves.

import { ProgressiveTiles, initSync } from './codecs/salsa_codecs.js';
import type { FromCodec, ToCodec } from './protocol.ts';

let tiles: ProgressiveTiles | null = null;
let port: MessagePort | null = null;

function reply(message: FromCodec, transfer: Transferable[] = []): void {
  port?.postMessage(message, transfer);
}

function onMessage(m: ToCodec): void {
  switch (m.type) {
    case 'module':
      initSync({ module: m.module });
      tiles = new ProgressiveTiles();
      return;
    case 'epoch':
      tiles?.free();
      tiles = new ProgressiveTiles();
      return;
    case 'begin':
      tiles?.begin_frame();
      return;
    case 'end':
      tiles?.end_frame();
      return;
    case 'delete':
      tiles?.delete_surface(m.surface);
      return;
    case 'decode': {
      if (tiles === null) {
        reply({ type: 'error', id: m.id, message: 'the codecs module never came' });
        return;
      }
      try {
        const packed = tiles.decode(m.surface, m.width, m.height, m.payload);
        reply({ type: 'tiles', id: m.id, packed }, [packed.buffer]);
      } catch (e) {
        reply({ type: 'error', id: m.id, message: e instanceof Error ? e.message : String(e) });
      }
      return;
    }
  }
}

self.addEventListener('message', (e: MessageEvent<{ type: 'port'; port: MessagePort }>) => {
  if (e.data.type !== 'port' || port !== null) return;
  port = e.data.port;
  port.addEventListener('message', (m: MessageEvent<ToCodec>) => onMessage(m.data));
  port.start();
});
