// The records stream: the API's `recording_records`' body (`GET
// /api/v1/recordings/{id}/records`), read incrementally as it arrives.
//
// The body: `n` (4 bytes, big-endian), the summary (`n` bytes of JSON, 2–4,194,304), the records as
// the recording stores them (`t_us` 8 bytes, `kind` 1, `len` 4, big-endian, then the payload), and
// the end: 13 zero bytes. A body that ends before its end marker is `truncated`; one that breaks
// the layout (a bad summary, a record over 1,048,640 bytes, a kind 0 that isn't the end marker, or
// bytes after the end) is `invalid_records`.

/** The largest summary. */
export const MAX_SUMMARY = 4 * 1024 * 1024;
/** The largest record payload (salsa-rec's `MAX_RECORD`). */
export const MAX_RECORD = 1_048_640;
export const HEAD = 13;

/** Record kinds the player reads (crates/salsa-rec). */
export const Kind = {
  lost: 6,
  event: 7,
  call: 16,
  reply: 19,
  display: 32,
  cursor: 33,
  pointer: 34,
  audio: 35,
} as const;

/** A timeline item: an agent's call, or a mark. */
export type TimelineItem =
  | { t_ms: number; kind: 'call'; call: number; tool: string; status: number | null }
  | { t_ms: number; kind: 'mark'; text: string };

/** The summary, with exactly these keys. */
export interface Summary {
  format: 1;
  recording: string;
  kind: string;
  target: string;
  principal: string;
  started_at: string;
  duration_ms: number;
  state: string;
  from_ms: number;
  start_ms: number;
  epochs_ms: number[];
  timeline: TimelineItem[];
  truncated: boolean;
}

/** One record. `t_us` fits a number: 2^53 µs is 285 years. */
export interface RecordEntry {
  t_us: number;
  kind: number;
  payload: Uint8Array;
}

export class RecordsError extends Error {
  readonly code: 'truncated' | 'invalid_records';
  constructor(code: 'truncated' | 'invalid_records', message: string) {
    super(message);
    this.code = code;
  }
}

function invalid(message: string): RecordsError {
  return new RecordsError('invalid_records', message);
}

const isInt = (v: unknown): v is number => typeof v === 'number' && Number.isSafeInteger(v) && v >= 0;
const isString = (v: unknown): v is string => typeof v === 'string';

function timelineItem(v: unknown): v is TimelineItem {
  if (typeof v !== 'object' || v === null) return false;
  const o = v as Record<string, unknown>;
  if (!isInt(o.t_ms)) return false;
  if (o.kind === 'call') {
    return isInt(o.call) && isString(o.tool) && (o.status === null || isInt(o.status));
  }
  return o.kind === 'mark' && isString(o.text);
}

/** The summary's JSON, checked: its keys in order and their types. */
export function parseSummary(bytes: Uint8Array): Summary {
  let v: unknown;
  try {
    v = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(bytes));
  } catch {
    throw invalid("the summary isn't JSON");
  }
  if (typeof v !== 'object' || v === null || Array.isArray(v)) throw invalid("the summary isn't an object");
  const o = v as Record<string, unknown>;
  const keys = [
    'format', 'recording', 'kind', 'target', 'principal', 'started_at', 'duration_ms', 'state',
    'from_ms', 'start_ms', 'epochs_ms', 'timeline', 'truncated',
  ];
  if (Object.keys(o).join() !== keys.join()) throw invalid("the summary's keys aren't the format's");
  const ok =
    o.format === 1 &&
    [o.recording, o.kind, o.target, o.principal, o.started_at, o.state].every(isString) &&
    [o.duration_ms, o.from_ms, o.start_ms].every(isInt) &&
    Array.isArray(o.epochs_ms) &&
    o.epochs_ms.every(isInt) &&
    Array.isArray(o.timeline) &&
    o.timeline.every(timelineItem) &&
    typeof o.truncated === 'boolean';
  if (!ok) throw invalid("the summary's values aren't the format's");
  return o as unknown as Summary;
}

/** Reads a records body pushed in chunks split anywhere. */
export class RecordsReader {
  /** The bytes not parsed yet, as they came. */
  #chunks: Uint8Array[] = [];
  #held = 0;
  /** How many bytes `#parse` needs before it can go on: a large record is joined once, not per chunk. */
  #need = 4;
  #summary: Summary | null = null;
  #records: RecordEntry[] = [];
  #ended = false;
  /** The bytes pushed so far. */
  bytes = 0;

  get summary(): Summary | null {
    return this.#summary;
  }

  /** The end marker came. */
  get ended(): boolean {
    return this.#ended;
  }

  /** The next chunk of the body. Throws `invalid_records` for a broken layout. */
  push(chunk: Uint8Array): void {
    if (chunk.length === 0) return;
    this.bytes += chunk.length;
    if (this.#ended) throw invalid('bytes after the end marker');
    this.#chunks.push(chunk);
    this.#held += chunk.length;
    if (this.#held >= this.#need) this.#parse(this.#joined());
  }

  /** The held chunks as one array. */
  #joined(): Uint8Array {
    if (this.#chunks.length === 1) return this.#chunks[0]!;
    const joined = new Uint8Array(this.#held);
    let at = 0;
    for (const c of this.#chunks) {
      joined.set(c, at);
      at += c.length;
    }
    return joined;
  }

  /** The records parsed since the last call, in order. */
  take(): RecordEntry[] {
    const out = this.#records;
    this.#records = [];
    return out;
  }

  /** The body ended: `truncated` unless its end marker came. */
  finish(): void {
    if (!this.#ended) throw new RecordsError('truncated', 'the records ended before their end marker');
  }

  #parse(buf: Uint8Array): void {
    let at = 0;
    const view = new DataView(buf.buffer, buf.byteOffset, buf.byteLength);
    if (this.#summary === null) {
      const n = view.getUint32(0);
      if (n < 2 || n > MAX_SUMMARY) throw invalid(`a summary of ${n} bytes`);
      if (buf.length < 4 + n) {
        this.#hold(buf, 0, 4 + n);
        return;
      }
      this.#summary = parseSummary(buf.subarray(4, 4 + n));
      at = 4 + n;
    }
    this.#need = HEAD;
    while (buf.length - at >= HEAD) {
      const hi = view.getUint32(at);
      const lo = view.getUint32(at + 4);
      const kind = buf[at + 8]!;
      const len = view.getUint32(at + 9);
      if (kind === 0) {
        if (hi !== 0 || lo !== 0 || len !== 0) throw invalid("a record of kind 0 that isn't the end marker");
        this.#ended = true;
        at += HEAD;
        if (at !== buf.length) throw invalid('bytes after the end marker');
        break;
      }
      if (len > MAX_RECORD) throw invalid(`a record of ${len} bytes`);
      if (hi >= 0x200000) throw invalid('a record time past 2^53 µs');
      if (buf.length - at - HEAD < len) {
        this.#need = HEAD + len;
        break;
      }
      // A copy: the payload outlives the chunk, and may be transferred to the display worker.
      const payload = buf.slice(at + HEAD, at + HEAD + len);
      this.#records.push({ t_us: hi * 0x1_0000_0000 + lo, kind, payload });
      at += HEAD + len;
    }
    this.#hold(buf, at, this.#need);
  }

  /** Keeps `buf` from `at` (a copy, so the chunk it came in can go) until `need` bytes are held. */
  #hold(buf: Uint8Array, at: number, need: number): void {
    const rest = buf.subarray(at);
    this.#chunks = rest.length === 0 ? [] : [rest.slice()];
    this.#held = rest.length;
    this.#need = need;
  }
}
