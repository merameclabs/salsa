// Workers started ahead. A browser takes tens of
// milliseconds to start a worker and run its script (about 25 ms for the net worker on the reference machine,
// twice that in a page that just loaded), and each session starts its own on the way to its first
// picture: a terminal its net worker, a desktop that and its display and codec workers. A page that
// calls `prepareSessions()` has one of each started while it is idle; a session takes the one that
// is ready, and the next is started `REFILL_SETTLE_MS` after a session has drawn its first
// picture, when the page is idle again: not during the session's own open, and not in the two or
// three frames the browser then takes to put that picture on the screen. (Started as the picture
// was drawn, a desktop's five or six workers were made and their scripts compiled in exactly
// those frames: nothing on a machine with cores to spare, and the picture's own time on one
// with two.) A page that never calls it starts each worker as the session needs it, as before.
//
// A worker that is ready runs nothing of its own: each one waits for its session's first message.
// One whose script failed to load is dropped as it is taken, and the session starts its own, which
// reports the failure as it always did.
//
// A session's key pair is made ahead too (`sessionKey`), with its public half read: WebCrypto
// answers in a task of its own, which at a click waits for the click's work to end, and a
// session whose key is at hand sets its net worker up and asks for its ticket in the turn its
// `open()` is called in. One key is one session's, as ever: a key taken is replaced as the
// workers are.

import { type AssetUrls, assetUrls, compiledWasm } from './assets.ts';
import { poolSize } from './display/pool.ts';
import { generatePopKey, publicJwk } from './net/pop.ts';
import type { PublicJwk } from './net/tickets.ts';
import { scriptUrl } from './trusted-types.ts';

/** A worker started ahead, and whether its script failed to load meanwhile. */
interface Ready {
  readonly worker: Worker;
  failed: boolean;
}

/** The workers ready, by script URL and name: at most one of each. */
const ready = new Map<string, Ready>();
/** The workers `prepareSessions()` keeps one of, ready: the same keys, with how to start one. */
const kept = new Map<string, () => Worker>();
/** The keys waiting for the page to be idle. */
const due = new Set<string>();

function keyOf(url: string | URL, name: string): string {
  return `${String(url)}\n${name}`;
}

function start(url: string | URL, name: string): Worker {
  return new Worker(url, { type: 'module', name });
}

/** Runs `work` once the page is idle (Safari has no `requestIdleCallback`: half a second on). */
function whenIdle(work: () => void): void {
  if (typeof requestIdleCallback === 'function') requestIdleCallback(work, { timeout: 2000 });
  else setTimeout(work, 500);
}

/** @internal How long after a session took a worker the next is started, if no session showed
 * its first picture meanwhile (which starts it sooner: `pictureShown`). */
export const REFILL_AFTER_MS = 5000;

/** @internal How long after a session's first picture the next workers and key are made: the
 * picture is on the screen by then, and what a desktop draws after its first frame mostly too. */
export const REFILL_SETTLE_MS = 1000;

/** The keys of workers sessions took, whose next waits for a first picture (or the time above). */
const taken = new Set<string>();
let fallback: ReturnType<typeof setTimeout> | null = null;

/** Starts the next of each worker taken, once the page is idle, and makes the next key. */
function refillTaken(): void {
  if (fallback !== null) clearTimeout(fallback);
  fallback = null;
  const keys = [...taken];
  taken.clear();
  for (const key of keys) refill(key);
  if (keyKept && madeKey === null) whenIdle(makeKey);
}

/** @internal A session's key pair and its public JWK. */
export interface MadeKey {
  readonly keys: CryptoKeyPair;
  readonly jwk: PublicJwk;
}

/** The key made ahead, if one is; whether one is being made; and whether `prepareSessions()`
 * keeps one. */
let madeKey: MadeKey | null = null;
let makingKey = false;
let keyKept = false;

function makeKey(): void {
  if (madeKey !== null || makingKey) return;
  makingKey = true;
  // No WebCrypto here, or no key: the session makes its own, and says so if it can't.
  void (async () => {
    const keys = await generatePopKey();
    madeKey = { keys, jwk: await publicJwk(keys.publicKey) };
  })()
    .catch(() => {})
    .finally(() => (makingKey = false));
}

/** @internal Keeps a key pair made ahead from now on (`prepareSessions()`): the first once the
 * page is idle. */
export function keepKey(): void {
  keyKept = true;
  whenIdle(makeKey);
}

/**
 * @internal The key pair made ahead for a session, with its public JWK, if `prepareSessions()`
 * has one ready: the session's alone from here. The next is made once a session has shown its
 * first picture and `REFILL_SETTLE_MS` have passed (or `REFILL_AFTER_MS`), when the page is idle.
 */
export function sessionKey(): MadeKey | null {
  const made = madeKey;
  madeKey = null;
  if (made !== null) fallback ??= setTimeout(refillTaken, REFILL_AFTER_MS);
  return made;
}

/** @internal A session drew its first picture: the workers and the key taken for it are
 * replaced `REFILL_SETTLE_MS` on, while the page is idle, rather than during its open (or the
 * next session's). */
export function pictureShown(): void {
  if (taken.size === 0 && !(keyKept && madeKey === null)) return;
  if (fallback !== null) clearTimeout(fallback);
  fallback = setTimeout(refillTaken, REFILL_SETTLE_MS);
}

/** Starts the worker `key` names when the page is next idle, unless one is ready or due. */
function refill(key: string): void {
  const make = kept.get(key);
  if (make === undefined || ready.has(key) || due.has(key)) return;
  due.add(key);
  whenIdle(() => {
    due.delete(key);
    if (ready.has(key)) return;
    let worker: Worker;
    try {
      worker = make();
    } catch {
      // Refused (CSP, Trusted Types): the session's own start says so.
      return;
    }
    const entry: Ready = { worker, failed: false };
    // A load failure is a plain `error` event; an exception in a running worker is an `ErrorEvent`,
    // and a worker that runs nothing of its own has none.
    worker.addEventListener('error', () => (entry.failed = true), { once: true });
    ready.set(key, entry);
  });
}

/**
 * @internal The worker at `url` named `name`, for a session: the one `prepareSessions()` started,
 * if it is ready, else a new one. The next is started once a session has shown its first picture
 * (or `REFILL_AFTER_MS` on), when the page is idle.
 */
export function sessionWorker(url: string | URL, name: string): Worker {
  const key = keyOf(url, name);
  const entry = ready.get(key);
  ready.delete(key);
  if (kept.has(key)) {
    taken.add(key);
    fallback ??= setTimeout(refillTaken, REFILL_AFTER_MS);
  }
  if (entry !== undefined && !entry.failed) return entry.worker;
  entry?.worker.terminate();
  return start(url, name);
}

/** @internal Keeps a worker at `url` named `name` ready from now on (`prepareSessions()`). */
export function keepReady(url: string | URL, name: string): void {
  const key = keyOf(url, name);
  kept.set(key, () => start(url, name));
  refill(key);
}

/** What `prepareSessions()` prepares for. */
export interface PrepareOptions {
  /** Where the sessions' files are, as `SessionOptions.assets` (default: the directory of
   * `salsa-client.js`). */
  readonly assets?: string | URL;
  /** The kinds of session to prepare for (default: both). */
  readonly kinds?: readonly ('terminal' | 'desktop')[];
}

/**
 * Prepares the page for the sessions it may open, so that the next one reaches its first picture
 * sooner: while the page is idle, it starts the workers a session would start (a terminal's, and
 * a desktop's) and compiles their WebAssembly, and it keeps one of each ready from then on, for as
 * long as the page lives. It costs the page those idle workers' memory (a few MB each). Sessions
 * made with the same `assets` take them. Call it once, when a session is likely; it is safe to
 * call again, and does nothing where workers can't be made.
 */
export function prepareSessions(options: PrepareOptions = {}): void {
  if (typeof Worker !== 'function') return;
  let assets: AssetUrls;
  try {
    assets = assetUrls(options.assets);
  } catch {
    return;
  }
  const kinds = options.kinds ?? ['terminal', 'desktop'];
  const wanted: [string, string][] = [[assets.netWorker, 'salsa-net']];
  if (kinds.includes('desktop')) {
    wanted.push([assets.displayWorker, 'salsa-display']);
    for (let k = 0; k < poolSize(navigator.hardwareConcurrency); k++) wanted.push([assets.codecWorker, `salsa-codec-${k}`]);
  }
  for (const [file, name] of wanted) {
    let url: string | URL;
    try {
      url = scriptUrl(file, assets.base);
    } catch {
      return;
    }
    keepReady(url, name);
  }
  keepKey();
  whenIdle(() => {
    if (kinds.includes('terminal')) compiledWasm(assets.ghosttyWasm).catch(() => {});
    if (kinds.includes('desktop')) compiledWasm(assets.codecsWasm).catch(() => {});
  });
}
