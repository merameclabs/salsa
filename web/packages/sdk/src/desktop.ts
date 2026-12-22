// `Desktop`: a desktop session over MCP (the Python SDK's desktop.py).
//
// Only MCP's `act` has what an agent loop needs: the step and its stale check, `call_id`, the hold
// for a person's confirmation that `model_safety` asks for, and `wait_event` for approvals and the
// lease. `act` sends the newest step, and returns what happened:
//
// - `ran`: the act ran; its screen, and the safety checks Salsa acknowledged.
// - `stale`: the screen changed since the step's screen, so nothing ran; the new screen.
// - `lease_returned`: a person paused the session or took it over, so nothing ran; once they
//   handed it back, the screen then. The act isn't sent again: the screen changed.
// - `stopped`: Salsa ran the act's first actions, then stopped, with why (`stopped`): the window
//   the rest would act in changed to one where Salsa's policy holds or forbids it.
//
// A held act (`approval_required`) waits for the person's decision and is then sent again, the
// same call, once: confirmed, it runs; declined, it rejects with `policy_denied`.

import { stderr } from 'node:process';

import { type Image, SalsaError, isObject } from './errors.ts';
import type { Mcp, ToolResult } from './mcp.ts';

/** An act's limits. */
export const MAX_ACTIONS = 32;
export const MAX_WAIT_MS = 25_000;
export const MAX_ONE_WAIT_MS = 10_000;
export const MAX_TYPE = 4_096;
/** How long one `wait_event` waits; the server caps it at 25 s too. */
const WAIT_EVENT_MS = 25_000;
const INSPECT = Symbol.for('nodejs.util.inspect.custom');

/** One action of an act, as MCP's `act` takes it (`{type: 'click', x, y}`, `{type: 'type', text}`…). */
export type Action = Readonly<Record<string, unknown>> & { readonly type: string };

/** A screen seen: the image, its size, the frame, and the pointer on it (image pixels). */
export class Screenshot {
  /** The image's bytes. */
  readonly data: Uint8Array;
  /** Its media type: `image/png`, or `image/jpeg` when the PNG was over the observation's
   * `max_bytes`. Send it with the bytes wherever a model's API names the image's type. */
  readonly mimeType: string;
  readonly width: number;
  readonly height: number;
  readonly frame: number | null;
  readonly cursor: { readonly x: number; readonly y: number } | null;
  #b64: string | null = null;

  constructor(image: Image, width: number, height: number, frame: number | null, cursor: { x: number; y: number } | null) {
    this.data = image.data;
    this.mimeType = image.mimeType;
    this.width = width;
    this.height = height;
    this.frame = frame;
    this.cursor = cursor;
  }

  /** The image as base64, encoded once: every result that carries this screen shares it. */
  base64(): string {
    this.#b64 ??= Buffer.from(this.data).toString('base64');
    return this.#b64;
  }

  [INSPECT](): string {
    return `Screenshot(${this.width}x${this.height}, ${this.mimeType}, ${this.data.byteLength} bytes, frame=${this.frame})`;
  }
}

export type ActStatus = 'ran' | 'stale' | 'lease_returned' | 'stopped';

/** What an act did. */
export interface ActOutcome {
  status: ActStatus;
  screenshot: Screenshot | null;
  /** The safety checks Salsa acknowledged (`{id}` each). */
  acknowledged: Record<string, unknown>[];
  /** When `lease_returned`: what the person did meanwhile. */
  humanActivity: Record<string, unknown> | null;
  /** How many of the caller's actions ran in full: all of them when `ran`; with `actAll`'s
   * consecutive acts, those of the acts before the one that didn't run; when `stopped`, those
   * before the action Salsa stopped at. */
  ranActions: number;
  /** When `stopped`: why Salsa didn't run the rest of the act (the act result's `stopped`). */
  stopped: string | null;
}

function outcome(status: ActStatus, screenshot: Screenshot | null = null, more: Partial<ActOutcome> = {}): ActOutcome {
  return { status, screenshot, acknowledged: [], humanActivity: null, ranActions: 0, stopped: null, ...more };
}

function cursorOf(observation: Record<string, unknown> | null): { x: number; y: number } | null {
  const c = observation?.cursor;
  return isObject(c) && Number.isInteger(c.x) && Number.isInteger(c.y) ? { x: c.x as number, y: c.y as number } : null;
}

function screenshotOf(image: Image | null, observation: unknown): Screenshot | null {
  if (image === null || !isObject(observation) || !isObject(observation.image)) return null;
  const frame = observation.frame;
  return new Screenshot(
    image,
    Number(observation.image.width ?? 0),
    Number(observation.image.height ?? 0),
    Number.isInteger(frame) ? (frame as number) : null,
    cursorOf(observation),
  );
}

function defaultOnApproval(approval: Record<string, unknown>): void {
  const where = approval.url ?? approval.id;
  stderr.write(`Salsa holds this action for a person's confirmation: ${String(where)}\n`);
}

function waitMs(action: Action): number {
  if (action.type === 'wait') return Number(action.ms ?? 0);
  if (action.type === 'drag') {
    const points = Array.isArray(action.path) ? action.path.length : 0;
    return Number(action.dwell_ms ?? 50) * points;
  }
  return 0;
}

/** What a `key_down` or `down` presses (a `key_up` or `up` releases). */
function held(action: Action): string | null {
  if (action.type === 'key_down' || action.type === 'key_up') return `key:${String(action.key ?? '').toLowerCase()}`;
  if (action.type === 'down' || action.type === 'up') return `button:${String(action.button ?? 'left')}`;
  return null;
}

/** An action an act sends, with how many of the caller's actions have run in full once it has. */
type Piece = readonly [Action, number];
interface Unit {
  readonly pieces: Piece[];
  readonly ends: number;
  readonly whole: boolean;
}

/** `actions` as the runs no act boundary may cut, in order. What a `key_down` or `down` holds
 * stays in one act up to its release (Salsa releases what an act holds at its end), and so does a
 * `type` cut at 4,096 characters; a wait over 10 s becomes several waits, which acts may divide. */
function units(actions: readonly Action[]): Unit[] {
  const out: Unit[] = [];
  const holding = new Set<string>();
  let current: Piece[] = [];
  actions.forEach((a, i) => {
    let pieces: Action[];
    if (a.type === 'wait' && Number(a.ms ?? 0) > MAX_ONE_WAIT_MS) {
      pieces = [];
      for (let left = Number(a.ms); left > 0; left -= MAX_ONE_WAIT_MS) pieces.push({ type: 'wait', ms: Math.min(left, MAX_ONE_WAIT_MS) });
    } else if (a.type === 'type' && String(a.text ?? '').length > MAX_TYPE) {
      const text = String(a.text);
      pieces = [];
      for (let j = 0; j < text.length; j += MAX_TYPE) pieces.push({ type: 'type', text: text.slice(j, j + MAX_TYPE) });
    } else {
      pieces = [{ ...a }];
    }
    // A caller's action has run in full once its last piece has.
    const counted: Piece[] = pieces.map((p, n) => [p, n === pieces.length - 1 ? i + 1 : i] as const);
    const what = held(a);
    if (what !== null && (a.type === 'key_down' || a.type === 'down')) holding.add(what);
    else if (what !== null) holding.delete(what);
    if (holding.size > 0 || current.length > 0) {
      current.push(...counted);
      if (holding.size === 0) {
        out.push({ pieces: current, ends: i + 1, whole: true });
        current = [];
      }
    } else if (a.type === 'type' && pieces.length > 1) {
      out.push({ pieces: counted, ends: i + 1, whole: true });
    } else {
      for (const c of counted) out.push({ pieces: [c], ends: c[1], whole: false });
    }
  });
  // Held to the end: Salsa releases it at the end of the act that holds the rest.
  if (current.length > 0) out.push({ pieces: current, ends: actions.length, whole: true });
  return out;
}

function tooBig(pieces: readonly Piece[]): boolean {
  return pieces.length > MAX_ACTIONS || pieces.reduce((sum, [p]) => sum + waitMs(p), 0) > MAX_WAIT_MS;
}

function plan(actions: readonly Action[]): [Piece[], number][] {
  const acts: [Piece[], number][] = [];
  let current: Piece[] = [];
  let done = 0;
  for (const { pieces, ends, whole } of units(actions)) {
    if (whole && pieces.length > 1 && tooBig(pieces)) {
      throw new SalsaError(
        'invalid_request',
        `keys or buttons are held, or text typed, across more than one act takes (${MAX_ACTIONS} actions, ` +
          `${MAX_WAIT_MS / 1000} s of waits, ${MAX_ACTIONS * MAX_TYPE} characters): Salsa releases what an act holds at its ` +
          'end, so hold them across fewer actions',
      );
    }
    if (current.length > 0 && tooBig([...current, ...pieces])) {
      acts.push([current, done]);
      current = [];
    }
    current.push(...pieces);
    done = ends;
  }
  if (current.length > 0) acts.push([current, done]);
  return acts;
}

/**
 * `actions` as consecutive acts, in order, each with how many of `actions` have run in full once
 * it has: each act at most 32 actions and 25 s of waits, a wait over 10 s as several, a type over
 * 4,096 characters as several. No act ends while a key or a button is held, since Salsa releases
 * what an act holds at its end, nor inside a cut `type`. Throws `SalsaError` (`invalid_request`,
 * nothing sent) when what is held, or one cut `type`, can't fit one act.
 */
export function planActs(actions: readonly Action[]): [Action[], number][] {
  return plan(actions).map(([part, done]) => [part.map(([p]) => p), done]);
}

/** What `Desktop.act` and `Desktop.actAll` take besides the actions. */
export interface ActOptions {
  /** `image` (the screenshots' pixels, the default), `norm1000` (0–999 on each axis) or `screen`. */
  readonly space?: 'image' | 'norm1000' | 'screen';
  /** Lets an intentional repeat (`Tab`, `Tab`) through Salsa's de-duplication. */
  readonly callId?: string;
  /** A model's safety checks (`{id, code, message}`): the act waits for a person's confirmation. */
  readonly modelSafety?: readonly Record<string, unknown>[];
  readonly justification?: string;
  /** Whether the result carries the screen (true by default). */
  readonly screenshot?: boolean;
}

/** What `Salsa.openDesktop` takes besides the target. */
export interface DesktopOptions {
  readonly runId?: string;
  /** Called when an act waits for a person's confirmation, with Salsa's approval (`id`, `url`,
   * `expires_at`). By default, a line on stderr with its URL. */
  readonly onApproval?: (approval: Record<string, unknown>) => void;
  /** Called once when an act waits for a person to hand the session back (`paused`,
   * `control_revoked`), with the error's data. */
  readonly onLeaseWait?: (details: Record<string, unknown>) => void;
  /** How long an act waits for the hand-back: an hour by default. */
  readonly leaseWaitMs?: number;
}

/** A desktop session over MCP: `handle`, `step`, `imageSize`, `screenshot()`, `act()`,
 * `actAll()`, `cursor()` and `close()`. */
export class Desktop {
  readonly handle: string;
  readonly runId: string | null;
  onApproval: (approval: Record<string, unknown>) => void;
  onLeaseWait: ((details: Record<string, unknown>) => void) | null;
  leaseWaitMs: number;
  /** The newest step: each act carries it. */
  step: string | null = null;
  /** The whole screen's image size, in pixels. */
  imageSize: { width: number; height: number } = { width: 0, height: 0 };
  /** The newest whole-screen screenshot. */
  last: Screenshot | null = null;
  readonly #mcp: Mcp;
  #observation: Record<string, unknown> | null = null;

  /** `Salsa.openDesktop` makes one, from `session_open`'s result. */
  constructor(mcp: Mcp, opened: ToolResult, options: DesktopOptions = {}) {
    this.#mcp = mcp;
    const sc = opened.structured;
    this.handle = String(sc.handle);
    this.runId = options.runId ?? null;
    this.onApproval = options.onApproval ?? defaultOnApproval;
    this.onLeaseWait = options.onLeaseWait ?? null;
    this.leaseWaitMs = options.leaseWaitMs ?? 3_600_000;
    if (isObject(sc.observation) && opened.image !== null) this.#saw(sc, opened.image);
  }

  /** Whether `session_open`'s result is a desktop's: it has a screen. */
  static isDesktop(opened: ToolResult): boolean {
    return isObject(opened.structured.observation) && opened.image !== null;
  }

  [INSPECT](): string {
    return `Desktop(handle=${JSON.stringify(this.handle)}, step=${JSON.stringify(this.step)}, imageSize=${this.imageSize.width}x${this.imageSize.height})`;
  }

  /** Takes a result's step, and its observation when it has one. */
  #saw(sc: Record<string, unknown>, image: Image | null): Screenshot | null {
    if (typeof sc.step === 'string') this.step = sc.step;
    const observation = sc.observation;
    if (!isObject(observation)) return null;
    this.#observation = observation;
    const shot = screenshotOf(image, observation);
    if (isObject(observation.image) && (observation.region === null || observation.region === undefined)) {
      this.imageSize = { width: Number(observation.image.width ?? 0), height: Number(observation.image.height ?? 0) };
      if (shot !== null) this.last = shot;
    }
    return shot;
  }

  #args(more: Record<string, unknown> = {}): Record<string, unknown> {
    const args: Record<string, unknown> = { handle: this.handle };
    if (this.runId !== null) args.run_id = this.runId;
    for (const [k, v] of Object.entries(more)) if (v !== undefined && v !== null) args[k] = v;
    return args;
  }

  /** The pointer on the newest whole-screen image, as Salsa last sent it. */
  cursor(): { x: number; y: number } | null {
    return cursorOf(this.#observation);
  }

  /** The screen now, in image pixels; `region` a part of the image. `maxBytes` (16,384 to
   * 3,145,728; Salsa's default the most) caps the image: a PNG over it comes as a JPEG
   * (`mimeType` `image/jpeg`), and one over it as a JPEG too rejects with `protocol` (Salsa left
   * it out). */
  async screenshot(
    region?: { x: number; y: number; width: number; height: number },
    options: { maxBytes?: number } = {},
  ): Promise<Screenshot> {
    const args = this.#args({ space: 'image', region, max_bytes: options.maxBytes });
    const result = await this.#mcp.call('observe', args);
    // observe's structuredContent is the observation itself, with the step.
    const sc = result.structured;
    const shot = this.#saw({ step: sc.step, observation: sc }, result.image);
    if (shot === null) throw new SalsaError('protocol', 'observe returned no image');
    return shot;
  }

  /** One act, at the newest step. */
  async act(actions: readonly Action[], options: ActOptions = {}): Promise<ActOutcome> {
    const args = this.#args({
      actions: [...actions],
      space: options.space ?? 'image',
      step: this.step,
      call_id: options.callId,
      model_safety: options.modelSafety !== undefined && options.modelSafety.length > 0 ? options.modelSafety : undefined,
      justification: options.justification,
    });
    args.return = options.screenshot === false ? 'none' : 'screenshot';
    let held: SalsaError;
    try {
      return this.#ran(await this.#mcp.call('act', args), actions.length);
    } catch (e) {
      if (!(e instanceof SalsaError)) throw e;
      if (e.code !== 'approval_required') return await this.#refused(e);
      held = e;
    }
    // Held for a person: wait for the decision, then the same call once.
    const approval = isObject(held.data?.approval) ? held.data.approval : {};
    this.onApproval(approval);
    await this.#waitApproval(approval);
    try {
      return this.#ran(await this.#mcp.call('act', args), actions.length);
    } catch (e) {
      if (!(e instanceof SalsaError) || e.code === 'approval_required') throw e;
      return await this.#refused(e);
    }
  }

  #ran(result: ToolResult, actions: number): ActOutcome {
    const sc = result.structured;
    const shot = this.#saw(sc, result.image);
    const acknowledged = Array.isArray(sc.acknowledged) ? sc.acknowledged.filter(isObject) : [];
    const done = outcome('ran', shot, { acknowledged, ranActions: actions });
    if (typeof sc.stopped === 'string') {
      // Salsa ran the act's first `actions` of them, and decided the rest not to run.
      done.status = 'stopped';
      done.stopped = sc.stopped;
      done.ranActions = Number.isInteger(sc.actions) ? Math.min(Math.max(sc.actions as number, 0), actions) : 0;
    }
    return done;
  }

  async #refused(e: SalsaError): Promise<ActOutcome> {
    const data = e.data ?? {};
    if (e.code === 'stale_observation') {
      let shot = this.#saw(data, e.image);
      if (typeof data.step !== 'string' || shot === null) shot = await this.screenshot();
      return outcome('stale', shot);
    }
    if (e.code === 'paused' || e.code === 'control_revoked') return await this.#waitLease(e);
    throw e;
  }

  async #waitApproval(approval: Record<string, unknown>): Promise<void> {
    if (typeof approval.id !== 'string') throw new SalsaError('protocol', 'approval_required named no approval');
    const until = typeof approval.expires_at === 'string' ? Date.parse(approval.expires_at) : Number.NaN;
    for (;;) {
      const result = await this.#mcp.call('wait_event', this.#args({ approval_id: approval.id, timeout_ms: WAIT_EVENT_MS }));
      if (result.structured.event === 'approval_decided') return;
      if (!Number.isNaN(until) && Date.now() >= until) return;
    }
  }

  async #waitLease(error: SalsaError): Promise<ActOutcome> {
    this.onLeaseWait?.(error.data ?? { code: error.code });
    const deadline = performance.now() + this.leaseWaitMs;
    for (;;) {
      const left = Math.floor(deadline - performance.now());
      if (left <= 0) throw error;
      const result = await this.#mcp.call('wait_event', this.#args({ timeout_ms: Math.min(WAIT_EVENT_MS, left) }));
      const sc = result.structured;
      if (sc.event === 'lease_returned') {
        const shot = this.#saw(sc, result.image) ?? (await this.screenshot());
        return outcome('lease_returned', shot, { humanActivity: isObject(sc.human_activity) ? sc.human_activity : null });
      }
    }
  }

  /**
   * `actions` as one act, or as consecutive acts when they exceed an act's limits (`planActs`: no
   * act ends while a key or a button is held): each act's `callId` is `callId` with `.0`, `.1`, …
   * appended, only the last returns the screen, and the first that doesn't run, or that Salsa
   * `stopped` part-way, ends the run (its outcome is the result, with `ranActions` the caller's
   * actions that ran in full, and when stopped, the screen now). Each act carries `modelSafety`
   * and `justification`, so a person confirms every part. With no actions but `modelSafety`, one
   * act of a 0 ms wait holds the checks for a person's confirmation.
   *
   * A `SalsaError` from an act after the first carries `ranActions`: what the acts before it ran.
   */
  async actAll(actions: readonly Action[], options: ActOptions = {}): Promise<ActOutcome> {
    let acts = plan(actions);
    if (acts.length === 0 && options.modelSafety !== undefined && options.modelSafety.length > 0) acts = [[[[{ type: 'wait', ms: 0 }, 0]], 0]];
    const screenshot = options.screenshot !== false;
    if (acts.length === 1) {
      const part = acts[0]![0];
      const one = await this.act(
        part.map(([p]) => p),
        options,
      );
      if (one.status === 'stopped') return await this.#stopped(one, part, 0, screenshot);
      one.ranActions = one.status === 'ran' ? actions.length : 0;
      return one;
    }
    let last = outcome('ran');
    const acknowledged: Record<string, unknown>[] = [];
    const seen = new Set<string>();
    let done = 0;
    for (const [i, [part, ends]] of acts.entries()) {
      try {
        last = await this.act(
          part.map(([p]) => p),
          {
            ...options,
            ...(options.callId === undefined ? {} : { callId: `${options.callId}.${i}` }),
            screenshot: screenshot && i === acts.length - 1,
          },
        );
      } catch (e) {
        if (e instanceof SalsaError) e.ranActions = done;
        throw e;
      }
      for (const a of last.acknowledged) {
        const key = JSON.stringify(a);
        if (!seen.has(key)) {
          seen.add(key);
          acknowledged.push(a);
        }
      }
      if (last.status === 'stopped') {
        last.acknowledged = acknowledged;
        return await this.#stopped(last, part, done, screenshot);
      }
      if (last.status !== 'ran') {
        last.ranActions = done;
        return last;
      }
      done = ends;
    }
    last.acknowledged = acknowledged;
    last.ranActions = done;
    return last;
  }

  /** An act of `actAll`'s that Salsa stopped once its first `ranActions` had run: the caller's
   * actions that ran in full (`before` of them before this act), and the screen now when the act
   * returned none. */
  async #stopped(done: ActOutcome, part: readonly Piece[], before: number, screenshot: boolean): Promise<ActOutcome> {
    const k = done.ranActions;
    done.ranActions = k > 0 ? part[k - 1]![1] : before;
    if (screenshot && done.screenshot === null) done.screenshot = await this.screenshot();
    return done;
  }

  /** Closes the session. */
  async close(): Promise<void> {
    await this.#mcp.call('session_close', { handle: this.handle });
  }
}
