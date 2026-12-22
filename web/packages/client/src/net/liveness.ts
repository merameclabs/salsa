// The client's half of SWP's heartbeat: a server that sends nothing for three heartbeat intervals
// is gone, unless this page didn't run meanwhile.
//
// A look at the clock that comes a whole heartbeat later than it was due means the page didn't
// run in between: its machine was paused (a VM's host can stop the whole VM for up to 15 s,
// the server's processes with it), or the tab was frozen. The server had no chance to be heard
// meanwhile, and its Pong for the page's next Ping comes a round trip later: the pause isn't its
// silence, and the count starts afresh. The edge does the same for its own pauses
// (crates/salsa-edge/src/swp.rs, `drive`). Without this, the page closed every link at the end of
// such a pause, a desktop's that was still opening among them, and the server then ended that
// session (browsers.walk's agent step).

/** A server that sends nothing for this many heartbeat intervals is gone. */
export const MISSED_HEARTBEATS = 3;

/** How often the page looks, for a heartbeat of `heartbeatMs`. */
export function livenessLookMs(heartbeatMs: number): number {
  return Math.max(100, heartbeatMs / 2);
}

export class Liveness {
  readonly #heartbeatMs: number;
  #lastReceived: number;
  #lastLook: number;

  /** `now`: when the server was last heard (its `Welcome`), in `performance.now()`'s time. */
  constructor(heartbeatMs: number, now: number) {
    this.#heartbeatMs = heartbeatMs;
    this.#lastReceived = now;
    this.#lastLook = now;
  }

  /** The server was heard at `now`. */
  received(now: number): void {
    this.#lastReceived = now;
  }

  /** A look at `now`, every [`livenessLookMs`]: whether the server is gone. */
  gone(now: number): boolean {
    const due = this.#lastLook + livenessLookMs(this.#heartbeatMs);
    this.#lastLook = now;
    if (now - due >= this.#heartbeatMs) {
      this.#lastReceived = now;
      return false;
    }
    return now - this.#lastReceived > this.#heartbeatMs * MISSED_HEARTBEATS;
  }
}
