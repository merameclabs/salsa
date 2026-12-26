// Worker → page delivery. Every message gets a number. It goes through the ring (ring.ts) when the
// page shared one and it fits, and by `postMessage` otherwise. The page applies messages strictly
// in number order, whichever way each came.

import type { FromWorker, Posted } from './protocol.ts';
import { Ring } from './ring.ts';

const encoder = /* @__PURE__ */ new TextEncoder();
const decoder = new TextDecoder();

/** `[u32 JSON length][JSON][bytes]`: a diff's data, or a cursor's pixels, stay out of the JSON. */
export function encodeMessage(message: FromWorker): Uint8Array {
  const data =
    message.type === 'diff'
      ? message.diff.data
      : message.type === 'cursor'
        ? message.cursor.pixels
        : new Uint8Array(0);
  const json = encoder.encode(JSON.stringify(message, (_k, v: unknown) => (v instanceof Uint8Array ? undefined : v)));
  const out = new Uint8Array(4 + json.length + data.length);
  new DataView(out.buffer).setUint32(0, json.length, true);
  out.set(json, 4);
  out.set(data, 4 + json.length);
  return out;
}

export function decodeMessage(bytes: Uint8Array<ArrayBuffer>): FromWorker {
  const length = new DataView(bytes.buffer, bytes.byteOffset).getUint32(0, true);
  const message = JSON.parse(decoder.decode(bytes.subarray(4, 4 + length))) as FromWorker;
  if (message.type === 'diff') message.diff.data = bytes.subarray(4 + length);
  if (message.type === 'cursor') message.cursor.pixels = bytes.subarray(4 + length);
  return message;
}

/** The worker's side. */
export class Outbox {
  #seq = 0;
  readonly #ring: Ring | undefined;
  readonly #post: (posted: Posted, transfer: Transferable[]) => void;

  constructor(ring: SharedArrayBuffer | undefined, post: (posted: Posted, transfer: Transferable[]) => void) {
    this.#ring = ring === undefined ? undefined : new Ring(ring);
    this.#post = post;
  }

  send(message: FromWorker, transfer: Transferable[] = []): void {
    const seq = ++this.#seq;
    if (this.#ring?.push(seq, encodeMessage(message))) {
      if (this.#ring.claimWake()) this.#post({ wake: true }, []);
      return;
    }
    this.#post({ seq, message }, transfer);
  }
}

/** The page's side: hands each message to `apply` once all those before it have been applied. */
export class Inbox {
  #next = 1;
  readonly #waiting = new Map<number, FromWorker>();
  readonly #ring: Ring | undefined;
  readonly #apply: (message: FromWorker) => void;
  readonly #report: (error: unknown) => void;

  /** `report` gets what `apply` throws; by default it is rethrown as uncaught, as from a message
   * handler, without ending the caller's animation frame. */
  constructor(
    ring: SharedArrayBuffer | undefined,
    apply: (message: FromWorker) => void,
    report: (error: unknown) => void = (e) =>
      queueMicrotask(() => {
        throw e;
      }),
  ) {
    this.#ring = ring === undefined ? undefined : new Ring(ring);
    this.#apply = apply;
    this.#report = report;
  }

  /** A posted message or wake. */
  posted(posted: Posted): void {
    if ('seq' in posted) this.#waiting.set(posted.seq, posted.message);
    this.drain();
  }

  /** Reads the ring, then applies what is in order. Call it from each animation frame too. */
  drain(): void {
    for (const { seq, payload } of this.#ring?.drain() ?? []) this.#waiting.set(seq, decodeMessage(payload));
    for (let m = this.#waiting.get(this.#next); m !== undefined; m = this.#waiting.get(this.#next)) {
      this.#waiting.delete(this.#next);
      this.#next += 1;
      try {
        this.#apply(m);
      } catch (e) {
        this.#report(e);
      }
    }
  }
}
