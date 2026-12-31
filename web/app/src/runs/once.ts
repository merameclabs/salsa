// A Start that is one run however often it is sent: each has a key (`start_key`), kept while its
// answer hasn't come, so that the same words started again are answered with the run they began. A
// 0.2.0 node, which a cluster upgraded node by node still has behind the same front as the node
// that served this app, knows no key: it refuses one and starts nothing. It gets the Start
// without, unless an earlier one went unanswered.

import { ApiError, type Run, type RunRequest } from '@salsa/api';

/** Whether `e` says nothing of whether the run started: no answer of the server's own came (the
 * connection broke, a proxy gave up), or it failed on the way. */
function unanswered(e: unknown): boolean {
  return !(e instanceof ApiError) || (e.status >= 500 && e.code === 'internal');
}

/** Whether `e` is the refusal of a node that doesn't know `start_key` (a 0.2.0 node during a
 * rolling upgrade). */
function refusesKey(e: unknown): boolean {
  return e instanceof ApiError && e.status === 400 && (e.errors ?? []).some((f) => f.name === '/start_key' && f.detail.includes("isn't a member"));
}

/** What an unanswered Start leaves: `safe` when the same one sent again starts no second run. */
export type Doubt = 'none' | 'safe' | 'unsafe';

/** A Start in doubt as it is written to storage: what it said, with no input's value. */
export interface KeptStart {
  readonly said: string;
  readonly key: string;
  readonly doubt: Doubt;
}

/** `said`, a request in JSON, with every input's value left out. */
function blank(said: string): string {
  const request = JSON.parse(said) as RunRequest;
  if (request.inputs == null) return said;
  return JSON.stringify({ ...request, inputs: Object.fromEntries(Object.keys(request.inputs).map((name) => [name, ''])) });
}

/** The run that a key's Start began, when the server refuses the key for asking something else now. */
export function startedInstead(e: unknown): string | null {
  if (!(e instanceof ApiError) || e.status !== 409 || e.code !== 'precondition_failed') return null;
  return /^start_key .* belongs to run ([^\s,]+),/.exec(e.detail)?.[1] ?? null;
}

export class Once {
  #said = '';
  /** `#said` came from storage, and has no input's value. */
  #blank = false;
  #key = '';
  #doubt: Doubt = 'none';

  /** What the last Start leaves in doubt. */
  get doubt(): Doubt {
    return this.#doubt;
  }

  /** Whether starting `request` now leaves behind one that may have started: another than the last,
   * which had no answer. */
  leaves(request: RunRequest): boolean {
    return this.#doubt !== 'none' && !this.#same(JSON.stringify(request));
  }

  #same(said: string): boolean {
    return this.#said !== '' && this.#said === (this.#blank ? blank(said) : said);
  }

  /** The last Start for storage, when it is in doubt: one still on its way (`going`) is. */
  pack(going: boolean): KeptStart | null {
    const doubt = going && this.#doubt === 'none' ? 'safe' : this.#doubt;
    return doubt === 'none' ? null : { said: this.#blank ? this.#said : blank(this.#said), key: this.#key, doubt };
  }

  /** The Start that `pack` gave. Its inputs typed otherwise now, the server refuses its key. */
  unpack({ said, key, doubt }: KeptStart): void {
    this.#said = said;
    this.#blank = true;
    this.#key = key;
    this.#doubt = doubt;
  }

  /** Forgets the last Start: the next one is its own. */
  forget(): void {
    this.#said = '';
    this.#doubt = 'none';
  }

  /** Starts `request` with `create`: the run it begins, or that the same one began before. */
  async start(request: RunRequest, create: (request: RunRequest) => Promise<Run>): Promise<Run> {
    const said = JSON.stringify(request);
    if (!this.#same(said) || this.#doubt === 'unsafe') {
      this.#key = `app-${Array.from(crypto.getRandomValues(new Uint8Array(16)), (b) => b.toString(16).padStart(2, '0')).join('')}`;
      this.#doubt = 'none';
    }
    this.#said = said;
    this.#blank = false;
    /** Another Start, or a sign-out, meanwhile: this answer says nothing of it. */
    const mine = this.#key;
    const doubt = (now: Doubt) => {
      if (this.#key === mine && this.#said === said) this.#doubt = now;
    };
    try {
      const run = await create({ ...request, start_key: mine });
      if (this.#key === mine) this.forget();
      return run;
    } catch (e) {
      if (!refusesKey(e)) {
        if (unanswered(e)) doubt('safe');
        // The key is another run's: the next Start has its own.
        else if (startedInstead(e) !== null) {
          if (this.#key === mine) this.forget();
        }
        // The server looks for the key before it refuses what was asked for: no run has it.
        else if (e instanceof ApiError && (e.status === 400 || e.status === 409)) doubt('none');
        throw e;
      }
      if (this.#doubt !== 'none') {
        doubt('unsafe');
        // Not this refusal, which says nothing of the earlier one.
        throw new Error('no answer came to an earlier start', { cause: e });
      }
      try {
        const run = await create(request);
        if (this.#key === mine) this.forget();
        return run;
      } catch (e) {
        if (unanswered(e)) doubt('unsafe');
        throw e;
      }
    }
  }
}
