// A recording's trajectory beside its video, with no
// DOM: `recording_trajectory`'s lines (the CLI's `--format trajectory`) as
// the entries the page lists, and where an act's pointer went, as the marks drawn over the video.
//
// The lines are the agent session's bytes, recorded: anything that isn't the shape expected is
// skipped or taken as null, never thrown.

/** A call or an approval, at its time in ms from the recording's start. */
export type TrajectoryEntry =
  | {
      readonly kind: 'call';
      readonly tMs: number;
      readonly call: number;
      readonly tool: string;
      /** `complete`, `error`, `rpc_error`, `input_required` or `incomplete`. */
      readonly outcome: string;
      readonly status: number | null;
      readonly arguments: unknown;
      readonly result: unknown;
      /** `{code, message}`, or null. */
      readonly error: { readonly code: unknown; readonly message: unknown } | null;
      /** The SHA-256 of each image its reply carried, in order. */
      readonly images: readonly string[];
    }
  | {
      readonly kind: 'approval';
      readonly tMs: number;
      readonly approval: string;
      readonly status: string;
      readonly call: number | null;
      readonly via: string | null;
      readonly action: string | null;
      readonly command: string | null;
      /** Its screen's SHA-256, when it was made with one. */
      readonly screen: string | null;
    };

export interface Trajectory {
  readonly entries: readonly TrajectoryEntry[];
  /** The end line's state (`complete`, `incomplete`, `live`), or null when it had none. */
  readonly state: string | null;
}

type Json = Record<string, unknown>;

function object(v: unknown): Json | null {
  return typeof v === 'object' && v !== null && !Array.isArray(v) ? (v as Json) : null;
}

function num(v: unknown): number | null {
  return typeof v === 'number' && Number.isFinite(v) ? v : null;
}

function str(v: unknown): string | null {
  return typeof v === 'string' ? v : null;
}

const SHA256 = /^[0-9a-f]{64}$/;

function sha(v: unknown): string | null {
  const s = str(v);
  return s !== null && SHA256.test(s) ? s : null;
}

/** The entries of `recording_trajectory`'s body, in its order (the recording's). */
export function parseTrajectory(text: string): Trajectory {
  const entries: TrajectoryEntry[] = [];
  let state: string | null = null;
  for (const line of text.split('\n')) {
    if (line.trim() === '') continue;
    let value: unknown;
    try {
      value = JSON.parse(line);
    } catch {
      continue;
    }
    const v = object(value);
    const call = object(v?.['call']);
    const approval = object(v?.['approval']);
    const end = object(v?.['end']);
    if (call !== null) {
      const n = num(call['call']);
      const tMs = num(call['t_ms']);
      if (n === null || tMs === null) continue;
      const error = object(call['error']);
      entries.push({
        kind: 'call',
        tMs,
        call: n,
        tool: str(call['tool']) ?? '',
        outcome: str(call['outcome']) ?? 'incomplete',
        status: num(call['status']),
        arguments: call['arguments'] ?? null,
        result: call['result'] ?? null,
        error: error === null ? null : { code: error['code'] ?? null, message: error['message'] ?? null },
        images: Array.isArray(call['images']) ? call['images'].map(sha).filter((s): s is string => s !== null) : [],
      });
    } else if (approval !== null) {
      const tMs = num(approval['t_ms']);
      const id = str(approval['approval']);
      if (tMs === null || id === null) continue;
      const screen = object(approval['screen']);
      entries.push({
        kind: 'approval',
        tMs,
        approval: id,
        status: str(approval['status']) ?? '',
        call: num(approval['call']),
        via: str(approval['via']),
        action: str(approval['action']),
        command: str(approval['command']),
        screen: sha(object(screen?.['image'])?.['sha256']),
      });
    } else if (end !== null) {
      state = str(end['state']);
    }
  }
  return { entries, state };
}

/** The entry the video has reached at `positionMs`: the newest at or before it, or -1. Entries
 * of one moment (an act and the approval it used, in the same millisecond) are reached together:
 * of those, the one the person sought (`sought`, an index) is the one reached. */
export function reachedEntry(entries: readonly TrajectoryEntry[], positionMs: number, sought = -1): number {
  let current = -1;
  for (let i = 0; i < entries.length; i++) {
    if (entries[i]!.tMs > positionMs) break;
    current = i;
  }
  return current >= 0 && entries[sought]?.tMs === entries[current]!.tMs ? sought : current;
}

/** A place an act's pointer went: `x` and `y` as fractions of the screen (0 to 1), a press (a
 * click, a button down or up) or a move (a move, a scroll, a drag's path), at its act's time. */
export interface PointerMark {
  readonly tMs: number;
  readonly call: number;
  readonly x: number;
  readonly y: number;
  readonly press: boolean;
}

/** How long a mark stays over the video after its act. */
export const MARK_MS = 2000;

/** An observation's image and screen, whole-screen, from a call's result: an observe's, or the
 * observation an act returned. */
function seenOf(result: unknown): { image: [number, number] | null; screen: [number, number] | null } {
  const r = object(result);
  const seen = object(r?.['observation']) ?? r;
  const size = (v: unknown): [number, number] | null => {
    const o = object(v);
    const w = num(o?.['width']);
    const h = num(o?.['height']);
    return w !== null && h !== null && w > 0 && h > 0 ? [w, h] : null;
  };
  // A region's image is never a coordinate frame.
  const whole = seen !== null && (seen['region'] === null || seen['region'] === undefined);
  return { image: whole ? size(seen?.['image']) : null, screen: size(seen?.['screen']) };
}

/** Where each act's pointer went, in order: its points mapped from the act's `space` (`image`,
 * the default: the newest whole-screen observation's image before it; `screen`: the newest
 * observation's screen, else `screen`, the video's own size; `norm1000`) to fractions of the
 * screen. Only an act that ran (`complete`) is marked: a held or refused one moved nothing. An
 * action with no point (a click where the pointer is) marks where the last one left it. A point
 * that can't be mapped yet (no observation came before it) isn't marked. */
export function pointerMarks(entries: readonly TrajectoryEntry[], screen: readonly [number, number] | null = null): PointerMark[] {
  const marks: PointerMark[] = [];
  let image: [number, number] | null = null;
  let seenScreen: [number, number] | null = null;
  let at: { x: number; y: number } | null = null;
  for (const e of entries) {
    if (e.kind !== 'call') continue;
    const args = object(e.arguments);
    const actions = args?.['actions'];
    // An act that was refused or held never moved the pointer.
    if (Array.isArray(actions) && e.outcome === 'complete') {
      const space = str(args?.['space']) ?? 'image';
      const frame = space === 'norm1000' ? ([1000, 1000] as const) : space === 'screen' ? (seenScreen ?? screen) : image;
      const map = (p: Json | null): { x: number; y: number } | null => {
        const x = num(p?.['x']);
        const y = num(p?.['y']);
        if (x === null || y === null || frame === null) return null;
        return { x: Math.min(1, Math.max(0, x / frame[0])), y: Math.min(1, Math.max(0, y / frame[1])) };
      };
      const mark = (p: { x: number; y: number } | null, press: boolean) => {
        if (p === null) return;
        at = p;
        marks.push({ tMs: e.tMs, call: e.call, x: p.x, y: p.y, press });
      };
      for (const raw of actions) {
        const a = object(raw);
        const type = str(a?.['type']);
        const press = type === 'click' || type === 'down' || type === 'up';
        if (press || type === 'move' || type === 'scroll') {
          const hasPoint = num(a?.['x']) !== null && num(a?.['y']) !== null;
          mark(hasPoint ? map(a) : press ? at : null, press);
        } else if (type === 'drag' && Array.isArray(a?.['path'])) {
          const path = a['path'] as unknown[];
          path.forEach((p, i) => mark(map(object(p)), i === 0 || i === path.length - 1));
        }
      }
    }
    const seen = seenOf(e.result);
    if (seen.image !== null) image = seen.image;
    if (seen.screen !== null) seenScreen = seen.screen;
  }
  return marks;
}

/** The marks shown at `positionMs`: those of the acts in the last [`MARK_MS`]. */
export function marksAt(marks: readonly PointerMark[], positionMs: number): PointerMark[] {
  return marks.filter((m) => m.tMs <= positionMs && positionMs < m.tMs + MARK_MS);
}

/** Where the picture of a `video`-sized video stands in a `box`-sized element that fits it whole
 * (`object-fit: contain`): its left, top, width and height in the element's pixels. */
export function fittedBox(box: readonly [number, number], video: readonly [number, number]): { left: number; top: number; width: number; height: number } {
  const [bw, bh] = box;
  const [vw, vh] = video;
  if (vw <= 0 || vh <= 0 || bw <= 0 || bh <= 0) return { left: 0, top: 0, width: bw, height: bh };
  const scale = Math.min(bw / vw, bh / vh);
  const width = vw * scale;
  const height = vh * scale;
  return { left: (bw - width) / 2, top: (bh - height) / 2, width, height };
}

/** A JSON value as the page shows it: indented, `null` for none. */
export function shown(value: unknown): string {
  return JSON.stringify(value ?? null, null, 2);
}
