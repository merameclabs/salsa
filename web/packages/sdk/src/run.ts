// `Run`: a task given to an agent that Salsa runs, started with `salsa.startRun`, followed,
// answered, and its result collected (the Python SDK's run.py).
//
// The agent works on the server, whatever becomes of this program: `salsa.run(id)` finds a run
// again. A `Run` reads each event once, in order, whichever of `events` and `result` reads it, and
// reads again by itself after a failure that may pass (the network, a restarting server, a rate limit).

import type { Api, Run as RunInfo, RunEvent, RunRequest } from '@salsa/api';

import { SalsaError, isObject } from './errors.ts';

const ENDED: ReadonlySet<string> = new Set(['done', 'failed', 'stopped', 'budget', 'killed']);
/** How long one read waits for a new event: the server's most. */
export const RUN_WAIT_MS = 25_000;
/** Reads that keep failing are tried again for this long, at most RETRY_MAX_MS apart. */
const RETRY_FOR_MS = 300_000;
const RETRY_MAX_MS = 10_000;
/** A start whose answer didn't come is sent again for this long (and once at least), with its key. */
const START_FOR_MS = 30_000;

/** What `Salsa.startRun` takes besides the task. */
export interface StartRunOptions {
  /** The target the agent works on, or several. */
  readonly target: string | readonly string[];
  /** The LLM provider; may be left out when you may use exactly one. */
  readonly provider?: string;
  /** Starts the run from a skill, with its `inputs`, with or without a task. */
  readonly skill?: string;
  readonly inputs?: Readonly<Record<string, string>>;
  /** A key of your own for this start (1 to 128 letters, digits, `.`, `_`, `:` and `-`), for a
   * program that may be stopped and run again: the same key with the same task and options returns
   * the run it started, whatever became of it. Without one, each start has a key of its own. */
  readonly startKey?: string;
}

/** How long to follow a run. */
export interface FollowOptions {
  /** Rejects with `timeout` after this long; the run goes on. */
  readonly timeoutMs?: number;
  /** Rejects with its reason once aborted; the run goes on. */
  readonly signal?: AbortSignal;
}

/** Who answers the run while `Run.result` waits for it. */
export interface ResultOptions extends FollowOptions {
  /** Answers the agent when it speaks to you and waits: your reply, or null to take what it said
   * as the result. */
  readonly onQuestion?: (text: string) => string | null | Promise<string | null>;
  /** Decides an action the policy holds: true lets it run, once. */
  readonly onConfirmation?: (text: string) => boolean | Promise<boolean>;
  /** Hears each event. */
  readonly onEvent?: (event: RunEvent) => void | Promise<void>;
}

/** Whether a 400 is a server's that doesn't know `start_key`. */
function refusesKey(e: SalsaError): boolean {
  const errors: unknown = e.data?.errors;
  return Array.isArray(errors) && errors.some((f: unknown) => isObject(f) && f.name === '/start_key' && String(f.detail).includes("isn't a member"));
}

/** `run_create` of `body`, sent again when no answer came, the server failed on the way or it
 * couldn't then: always with one key, so that however many arrive, they start one run. */
export async function start(api: Api, body: RunRequest, startKey: string | undefined): Promise<RunInfo> {
  const start_key = startKey ?? `salsa-sdk-${Buffer.from(crypto.getRandomValues(new Uint8Array(16))).toString('hex')}`;
  const began = performance.now();
  let unanswered: SalsaError | null = null;
  let pause = 1000;
  for (let tries = 1; ; tries++) {
    try {
      return await api.runCreate({ ...body, start_key });
    } catch (e) {
      if (!(e instanceof SalsaError)) throw e;
      const status = e.status ?? 0;
      if (status === 400 && refusesKey(e)) {
        // A server from before keys, which started nothing now. Without a key nothing says whether
        // an earlier try did, so only a first one is sent again.
        if (unanswered !== null) throw unanswered;
        if (startKey !== undefined) throw e;
        return api.runCreate(body);
      }
      if (!(e.code === 'unreachable' || status >= 500)) throw e;
      if (status !== 503) unanswered = e;
      if (tries > 1 && performance.now() - began > START_FOR_MS) throw e;
      await sleep(Math.max(pause, (e.retryAfter ?? 0) * 1000), undefined);
      pause = Math.min(2 * pause, RETRY_MAX_MS);
    }
  }
}

/** `ms` from now, or `signal`'s reason thrown. */
async function sleep(ms: number, signal: AbortSignal | undefined): Promise<void> {
  signal?.throwIfAborted();
  await new Promise<void>((resolve) => {
    const wake = (): void => {
      clearTimeout(timer);
      signal?.removeEventListener('abort', wake);
      resolve();
    };
    const timer = setTimeout(wake, ms);
    signal?.addEventListener('abort', wake);
  });
  signal?.throwIfAborted();
}

/** An agent's run on a task. */
export class Run {
  #info: RunInfo;
  readonly #api: Api;
  readonly #waitMs: number;
  #after: number | undefined;
  // The newest `asking` event, and the newest one answered here.
  #asked = -1;
  #answered = -1;
  // The words of each confirmation seen, and those decided here.
  readonly #held = new Map<string, string>();
  // Those whose event doesn't say all that the action does.
  readonly #more = new Set<string>();
  readonly #decided = new Set<string>();

  constructor(api: Api, info: RunInfo, waitMs: number = RUN_WAIT_MS) {
    this.#api = api;
    this.#info = info;
    this.#waitMs = Math.min(waitMs, RUN_WAIT_MS);
  }

  /** The run as last read: the API's `Run`. */
  get info(): RunInfo {
    return this.#info;
  }

  /** Its id, `ru-…`: `salsa.run` finds it again by it. */
  get id(): string {
    return this.#info.id;
  }

  /** Its state as last read: `starting`, `running`, `waiting` (for a confirmation), `asking` (for
   * your reply), `sleeping`, `retrying`, or how it ended: `done`, `failed`, `stopped`, `budget` or
   * `killed`. */
  get state(): RunInfo['state'] {
    return this.#info.state;
  }

  get ended(): boolean {
    return ENDED.has(this.state);
  }

  /** While it is `asking`: what the agent said, which waits for your reply. */
  get question(): string | null {
    return this.#info.answer;
  }

  /** The events since the last read, waiting for one; `info` as it is now. */
  async #read(deadline: number, signal: AbortSignal | undefined): Promise<readonly RunEvent[]> {
    let failingSince: number | null = null;
    let pause = 1000;
    for (;;) {
      signal?.throwIfAborted();
      const left = Math.min(this.#waitMs, deadline - performance.now());
      if (left <= 0) throw new SalsaError('timeout', `run ${this.id} is still ${this.state}: it goes on`, { retryable: true });
      const query = { wait_ms: Math.floor(left), ...(this.#after === undefined ? {} : { after: this.#after }) };
      try {
        const read = await this.#api.runEvents(this.id, query, signal === undefined ? undefined : { signal });
        this.#info = read.run;
        for (const event of read.events) {
          this.#after = event.seq;
          if (event.kind === 'asking') this.#asked = event.seq;
          else if (event.kind === 'confirmation') {
            const approval = String(event.detail.approval);
            this.#held.set(approval, event.text);
            if (event.detail.cut || event.detail.more) this.#more.add(approval);
          }
        }
        return read.events;
      } catch (e) {
        if (!(e instanceof SalsaError) || !(e.retryable || (e.status ?? 0) >= 500)) throw e;
        const now = performance.now();
        failingSince ??= now;
        if (now - failingSince > RETRY_FOR_MS) throw e;
        await sleep(Math.max(0, Math.min(Math.max(pause, (e.retryAfter ?? 0) * 1000), deadline - now)), signal);
        pause = Math.min(2 * pause, RETRY_MAX_MS);
      }
    }
  }

  /** What happens in the run, as it happens, until it ends: each event's `kind`, `text` and
   * `detail`. An `asking` waits for `reply`, a `confirmation` for `confirm` or `decline`. */
  async *events(options: FollowOptions = {}): AsyncGenerator<RunEvent, void, undefined> {
    const deadline = performance.now() + (options.timeoutMs ?? Infinity);
    for (;;) {
      const events = await this.#read(deadline, options.signal);
      yield* events;
      if (this.ended && events.length === 0) return;
    }
  }

  /**
   * Waits for the run to end, and resolves to what the agent says it did.
   *
   * A run that ends any other way than done rejects with `SalsaError` `run_failed`, `run_stopped`,
   * `run_budget` or `run_killed`, with why. One that waits for what no handler answers rejects with
   * `needs_reply` or `needs_decision` with the words, and after `timeoutMs`, `timeout`: the run goes
   * on, and `result` may be called again.
   */
  async result(options: ResultOptions = {}): Promise<string> {
    const { onQuestion, onConfirmation, onEvent, signal } = options;
    const deadline = performance.now() + (options.timeoutMs ?? Infinity);
    for (;;) {
      const events = await this.#read(deadline, signal);
      for (const event of events) await onEvent?.(event);
      if (this.ended && events.length === 0) break;
      const { waiting } = this.#info;
      if (this.state === 'asking' && this.#asked > this.#answered) {
        const question = this.question ?? '';
        if (onQuestion === undefined) {
          throw new SalsaError('needs_reply', `the agent waits for your reply (reply(), or onQuestion): ${question}`, { data: { ...this.#info } });
        }
        const asked = this.#asked;
        const reply = await onQuestion(question);
        await this.#unlessStale(() => (reply === null ? this.done() : this.reply(reply)));
        this.#answered = asked;
      } else if (this.state === 'waiting' && waiting !== null && !this.#decided.has(waiting)) {
        const held = await this.#whole(waiting);
        if (held === null) {
          // Decided elsewhere since.
          this.#decided.add(waiting);
          continue;
        }
        if (onConfirmation === undefined) {
          throw new SalsaError(
            'needs_decision',
            `an action waits for your decision (confirm(${waiting}) or decline(${waiting}), or onConfirmation): ${held}`,
            { data: { ...this.#info } },
          );
        }
        const confirmed = await onConfirmation(held);
        await this.#unlessStale(() => this.#decide(waiting, confirmed ? 'confirm' : 'decline'));
        this.#decided.add(waiting);
      }
    }
    const summary = this.#info.summary ?? '';
    if (this.state !== 'done') throw new SalsaError(`run_${this.state}`, summary, { data: { ...this.#info } });
    return summary;
  }

  /** All that the held action does, in words; null for one that is gone. Its event leaves out what may
   * be a secret or is long, so that is asked for: no one decides on part of it. */
  async #whole(approval: string): Promise<string | null> {
    if (this.#more.has(approval)) {
      try {
        this.#held.set(approval, (await this.#api.runConfirmation(this.id, approval)).text);
      } catch (e) {
        if (e instanceof SalsaError && e.code === 'not_found') return null;
        throw e;
      }
      this.#more.delete(approval);
    }
    return this.#held.get(approval) ?? '';
  }

  /** `act`, or nothing when it came too late: someone else answered, or the run ended (whose
   * confirmations are gone: `not_found`). */
  async #unlessStale(act: () => Promise<void>): Promise<void> {
    try {
      await act();
    } catch (e) {
      if (!(e instanceof SalsaError && (e.code === 'stale' || e.code === 'not_found'))) throw e;
    }
  }

  /** Says something to the agent: the answer it asked for or, at any time, a new direction. */
  async reply(text: string): Promise<void> {
    const asked = this.#asked;
    await this.#api.runMessage(this.id, { text });
    this.#answered = asked;
  }

  /** Lets a held action run, once: the one of the `confirmation` event that was shown, or of its id
   * (`ap-…`: `info.waiting`, read when it was shown). Another action that waits by now stays held;
   * one decided or gone since rejects with `stale` or `not_found`. */
  async confirm(shown: RunEvent | string): Promise<void> {
    await this.#decide(shown, 'confirm');
  }

  /** Refuses a held action, named as `confirm` names it; the agent hears that you declined, and goes
   * on. */
  async decline(shown: RunEvent | string): Promise<void> {
    await this.#decide(shown, 'decline');
  }

  async #decide(shown: RunEvent | string, decision: 'confirm' | 'decline'): Promise<void> {
    const approval = typeof shown === 'string' ? shown : String(shown.detail.approval);
    await this.#api.runDecide(this.id, approval, { decision });
    this.#decided.add(approval);
  }

  /** Ends a run that is `asking`: what it said is its result. */
  async done(): Promise<void> {
    this.#info = await this.#api.runDone(this.id);
  }

  /** Ends the wait of a run that is `sleeping`: it looks now. */
  async wake(): Promise<void> {
    this.#info = await this.#api.runWake(this.id);
  }

  /** Stops the run, wherever it is. */
  async stop(): Promise<void> {
    this.#info = await this.#api.runStop(this.id);
  }
}
