// The net worker's fast path to the page: a single-producer, single-consumer ring of records in a
// SharedArrayBuffer. Chrome defers a page's message tasks after a key press whose handling asked
// for a frame, until that frame has been drawn (DeferRendererTasksAfterInput), so an echo posted
// as a message is then painted a frame late. The page reads this ring from its animation-frame
// callback, which isn't deferred, whenever it runs one (link.ts), and at the worker's wake
// otherwise: a key whose handler asks for no frame defers nothing.
//
// A record is `[u32 seq][u32 length][payload][padding to 4]`, written at positions that wrap the
// data area. The control words count bytes and wrap at 2^32, so the capacity is a power of two.

/** Control words: what the writer has published, what the reader has consumed, and the wake flag. */
const WRITE = 0;
const READ = 1;
const WAKE = 2;
const CONTROL_BYTES = 16;
const RECORD_HEADER = 8;

/** The bytes a record with an `n`-byte payload takes, padding included. */
const recordLength = (n: number): number => RECORD_HEADER + ((n + 3) & ~3);

/** The data area of a page's ring: 1 MiB. A message that doesn't fit goes by `postMessage`. */
export const RING_CAPACITY = 1 << 20;

export interface RingRecord {
  seq: number;
  payload: Uint8Array<ArrayBuffer>;
}

export class Ring {
  readonly #control: Int32Array;
  readonly #data: Uint8Array;
  readonly #header = new DataView(new ArrayBuffer(RECORD_HEADER));

  /** A new, empty ring's buffer, to share between the page and the worker. */
  static buffer(capacity = RING_CAPACITY): SharedArrayBuffer {
    if (capacity < RECORD_HEADER || (capacity & (capacity - 1)) !== 0) throw new RangeError('capacity: a power of two');
    return new SharedArrayBuffer(CONTROL_BYTES + capacity);
  }

  constructor(buffer: SharedArrayBuffer) {
    this.#control = new Int32Array(buffer, 0, CONTROL_BYTES / 4);
    this.#data = new Uint8Array(buffer, CONTROL_BYTES);
  }

  /** The writer's side: appends one record, or returns false and writes nothing if it doesn't fit. */
  push(seq: number, payload: Uint8Array): boolean {
    const size = this.#data.length;
    const length = recordLength(payload.length);
    const write = Atomics.load(this.#control, WRITE) >>> 0;
    const used = (write - (Atomics.load(this.#control, READ) >>> 0)) >>> 0;
    if (length > size - used) return false;
    this.#header.setUint32(0, seq >>> 0, true);
    this.#header.setUint32(4, payload.length, true);
    this.#copyIn(write, new Uint8Array(this.#header.buffer));
    this.#copyIn(write + RECORD_HEADER, payload);
    // Publishes the record: the reader sees its bytes once it sees the new position.
    Atomics.store(this.#control, WRITE, (write + length) | 0);
    return true;
  }

  /** The writer's side, after a push: true when the reader must be woken (no wake is pending). */
  claimWake(): boolean {
    return Atomics.compareExchange(this.#control, WAKE, 0, 1) === 0;
  }

  /** The reader's side: removes and returns every published record, oldest first. */
  drain(): RingRecord[] {
    // Cleared first, so a record published after this read wakes the reader again.
    Atomics.store(this.#control, WAKE, 0);
    const write = Atomics.load(this.#control, WRITE) >>> 0;
    let read = Atomics.load(this.#control, READ) >>> 0;
    const records: RingRecord[] = [];
    while (read !== write) {
      const header = this.#copyOut(read, RECORD_HEADER);
      const view = new DataView(header.buffer);
      const seq = view.getUint32(0, true);
      const length = view.getUint32(4, true);
      records.push({ seq, payload: this.#copyOut(read + RECORD_HEADER, length) });
      read = (read + recordLength(length)) >>> 0;
    }
    Atomics.store(this.#control, READ, read | 0);
    return records;
  }

  #copyIn(position: number, bytes: Uint8Array): void {
    const at = position % this.#data.length;
    const first = Math.min(bytes.length, this.#data.length - at);
    this.#data.set(bytes.subarray(0, first), at);
    this.#data.set(bytes.subarray(first), 0);
  }

  #copyOut(position: number, length: number): Uint8Array<ArrayBuffer> {
    const at = position % this.#data.length;
    const first = Math.min(length, this.#data.length - at);
    const out = new Uint8Array(length);
    out.set(this.#data.subarray(at, at + first));
    out.set(this.#data.subarray(0, length - first), first);
    return out;
  }
}
