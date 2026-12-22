// The Progressive pool, from the display worker's side: `size` workers, each
// owning the tiles whose (x_idx + y_idx) % size is its index. Every worker sees every Epoch,
// FrameBegin, FrameEnd and DeleteSurface, in message order, since a REGION redraws a worker's
// earlier tiles. A payload is split (`progressive_split`, skipped for one worker) and part k
// is posted to worker k, transferred; the tiles come back transferred, and a payload's promise
// resolves once every part's have. No SharedArrayBuffer.

import type { FromCodec, ToCodec } from './protocol.ts';
import { type Tile, unpackParts, unpackTiles } from './tiles.ts';

/** The pool's size for a browser with `cores` logical processors: one is left for the rest. */
export function poolSize(cores: number | undefined): number {
  return Math.min(4, Math.max(1, (cores ?? 1) - 1));
}

interface Pending {
  left: number;
  parts: Tile[][];
  resolve: (tiles: Tile[]) => void;
  reject: (e: Error) => void;
}

/** A buffer of its own for `bytes`, so it can be transferred without detaching anything else. */
function own(bytes: Uint8Array): Uint8Array {
  return bytes.byteOffset === 0 && bytes.byteLength === bytes.buffer.byteLength ? bytes : bytes.slice();
}

export class Pool {
  readonly #ports: MessagePort[];
  #next = 0;
  #pending = new Map<number, Pending>();

  constructor(ports: MessagePort[]) {
    this.#ports = ports;
    ports.forEach((port, k) => {
      port.addEventListener('message', (e: MessageEvent<FromCodec>) => this.#reply(k, e.data));
      port.start();
    });
  }

  get size(): number {
    return this.#ports.length;
  }

  /** The compiled codecs, for each worker. */
  module(module: WebAssembly.Module): void {
    this.#each({ type: 'module', module });
  }

  /** An Epoch: each worker's tiles start again, after the payloads posted before it. */
  epoch(): void {
    this.#each({ type: 'epoch' });
  }

  begin(): void {
    this.#each({ type: 'begin' });
  }

  end(): void {
    this.#each({ type: 'end' });
  }

  delete(surface: number): void {
    this.#each({ type: 'delete', surface });
  }

  /** The payloads in flight are dropped, at an attachment's edge: their answers are ignored,
   * and their promises reject. */
  forget(): void {
    for (const p of this.#pending.values()) p.reject(new Error('forgotten'));
    this.#pending.clear();
  }

  /** Decodes a Progressive payload for surface `surface` of `width` × `height` across the pool:
   * its tiles, worker by worker, each worker's in the order it returned them. `split` is the
   * codecs' `progressive_split`. A split that fails throws; a worker's error rejects. */
  decode(
    surface: number,
    width: number,
    height: number,
    payload: Uint8Array,
    split: (payload: Uint8Array, parts: number) => Uint8Array,
  ): Promise<Tile[]> {
    const n = this.#ports.length;
    const parts = n === 1 ? [own(payload)] : unpackParts(split(payload, n)).map((p) => p.slice());
    const id = ++this.#next;
    const done = new Promise<Tile[]>((resolve, reject) => {
      this.#pending.set(id, { left: n, parts: new Array<Tile[]>(n).fill([]), resolve, reject });
    });
    parts.forEach((part, k) => {
      const message: ToCodec = { type: 'decode', id, surface, width, height, payload: part };
      this.#ports[k]!.postMessage(message, [part.buffer]);
    });
    return done;
  }

  #each(message: ToCodec): void {
    for (const port of this.#ports) port.postMessage(message);
  }

  #reply(k: number, m: FromCodec): void {
    const p = this.#pending.get(m.id);
    if (p === undefined) return;
    if (m.type === 'error') {
      this.#pending.delete(m.id);
      p.reject(new Error(m.message));
      return;
    }
    try {
      p.parts[k] = unpackTiles(m.packed);
    } catch (e) {
      this.#pending.delete(m.id);
      p.reject(e instanceof Error ? e : new Error(String(e)));
      return;
    }
    p.left -= 1;
    if (p.left === 0) {
      this.#pending.delete(m.id);
      p.resolve(p.parts.flat());
    }
  }
}
