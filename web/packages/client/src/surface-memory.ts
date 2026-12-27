// The size each target's desktop last had, kept in the page's storage.
//
// A vnc desktop's size is its server's, which the page learns as the session opens: only then
// could its canvas take that size, and a canvas that changes size is laid out, painted and
// committed by the page's thread before anything drawn on it shows, three or four frames in
// all. Measured on a LAN, the desktop's first picture was drawn 10 to 25 ms after its size
// came, and waited for the rest of that. A desktop mostly has the size it had last time: the
// session's canvas takes the remembered one as `open()` is called, and the first picture is
// drawn on a canvas the page is done with. A size that is no longer the desktop's costs what
// having none did: the canvas takes the true one when it comes.

/** The storage's key: one JSON object, target → [width, height], oldest first. */
export const SURFACES_KEY = 'salsa.surfaces';
/** How many targets' sizes are kept: the ones opened last. */
export const SURFACES_KEPT = 32;
/** A surface's largest side (crates/salsa-proto/README.md §6b). */
const MAX_SIDE = 8192;

/** The storage this reads and writes: the page's, or a test's. */
export type SurfaceStorage = Pick<Storage, 'getItem' | 'setItem'>;

function pageStorage(): SurfaceStorage | null {
  try {
    return globalThis.localStorage ?? null;
  } catch {
    // No storage here (a sandboxed frame, a browser that refuses it): nothing is remembered.
    return null;
  }
}

function side(n: unknown): n is number {
  return typeof n === 'number' && Number.isInteger(n) && n >= 1 && n <= MAX_SIDE;
}

function read(storage: SurfaceStorage): Map<string, [number, number]> {
  const kept = new Map<string, [number, number]>();
  try {
    const stored: unknown = JSON.parse(storage.getItem(SURFACES_KEY) ?? '{}');
    if (typeof stored !== 'object' || stored === null) return kept;
    for (const [target, size] of Object.entries(stored)) {
      if (Array.isArray(size) && size.length === 2 && side(size[0]) && side(size[1])) kept.set(target, [size[0], size[1]]);
    }
  } catch {
    // Not what this wrote: nothing is remembered, and the next size written replaces it.
  }
  return kept;
}

/** The size `target`'s desktop had when a session of this browser's last saw it, if any. */
export function lastSurface(target: string, storage: SurfaceStorage | null = pageStorage()): [number, number] | null {
  if (storage === null) return null;
  return read(storage).get(target) ?? null;
}

/** `target`'s desktop is `width` × `height`: remembered as its last, the newest of
 * `SURFACES_KEPT`. Written only when it changes what is kept. */
export function rememberSurface(target: string, width: number, height: number, storage: SurfaceStorage | null = pageStorage()): void {
  if (storage === null || !side(width) || !side(height)) return;
  const kept = read(storage);
  const last = [...kept.keys()].at(-1);
  const had = kept.get(target);
  if (last === target && had !== undefined && had[0] === width && had[1] === height) return;
  kept.delete(target);
  kept.set(target, [width, height]);
  const newest = [...kept].slice(-SURFACES_KEPT);
  try {
    storage.setItem(SURFACES_KEY, JSON.stringify(Object.fromEntries(newest)));
  } catch {
    // Full, or refused: the next open has no size ahead, as before.
  }
}
