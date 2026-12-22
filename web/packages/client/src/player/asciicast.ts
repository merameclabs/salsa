// asciicast v2, as the recordings API sends it: a header line, then one
// `[seconds, code, data]` event per line, sorted by time. The player reads `o` (output), `r`
// (resize, "COLSxROWS"), and keeps `i` (input) and `m` (markers), which change nothing on the
// screen.

/** The cast's first line. */
export interface CastHeader {
  version: 2;
  width: number;
  height: number;
  timestamp?: number;
  title?: string;
}

/** One event, its time in milliseconds. */
export interface CastEvent {
  ms: number;
  code: 'o' | 'i' | 'r' | 'm';
  data: string;
}

export interface Cast {
  header: CastHeader;
  events: CastEvent[];
}

const CODES = new Set(['o', 'i', 'r', 'm']);

function positiveInt(v: unknown): v is number {
  return typeof v === 'number' && Number.isInteger(v) && v > 0 && v <= 0xffff;
}

/** Parses a cast; throws on anything that isn't asciicast v2 as Salsa writes it. Events of other
 * codes are left out. */
export function parseCast(text: string): Cast {
  const lines = text.split('\n').filter((l) => l !== '');
  const first = lines[0];
  if (first === undefined) throw new Error('the cast is empty');
  const header = JSON.parse(first) as Record<string, unknown>;
  if (header === null || typeof header !== 'object' || Array.isArray(header)) throw new Error("the cast's header isn't an object");
  if (header['version'] !== 2) throw new Error(`asciicast version ${String(header['version'])}, not 2`);
  if (!positiveInt(header['width']) || !positiveInt(header['height'])) throw new Error("the cast's size is malformed");
  const events: CastEvent[] = [];
  let last = 0;
  for (const line of lines.slice(1)) {
    const e = JSON.parse(line) as unknown;
    if (!Array.isArray(e) || e.length !== 3 || typeof e[0] !== 'number' || typeof e[1] !== 'string' || typeof e[2] !== 'string') {
      throw new Error(`a malformed event: ${line.slice(0, 80)}`);
    }
    const ms = e[0] * 1000;
    if (!Number.isFinite(ms) || ms < last) throw new Error('the events are out of order');
    last = ms;
    if (CODES.has(e[1])) events.push({ ms, code: e[1] as CastEvent['code'], data: e[2] });
  }
  return {
    header: {
      version: 2,
      width: header['width'],
      height: header['height'],
      ...(typeof header['timestamp'] === 'number' ? { timestamp: header['timestamp'] } : {}),
      ...(typeof header['title'] === 'string' ? { title: header['title'] } : {}),
    },
    events,
  };
}

/** A resize event's size, or null if it isn't "COLSxROWS". */
export function resizeOf(data: string): { cols: number; rows: number } | null {
  const m = /^(\d{1,5})x(\d{1,5})$/.exec(data);
  if (m === null) return null;
  const cols = Number(m[1]);
  const rows = Number(m[2]);
  return positiveInt(cols) && positiveInt(rows) ? { cols, rows } : null;
}

/** Milliseconds as `M:SS`. */
export function clock(ms: number): string {
  const s = Math.max(0, Math.floor(ms / 1000));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
}
