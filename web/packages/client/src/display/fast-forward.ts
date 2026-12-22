// Fast-forward: a passthrough FrameEnd is presented only when no later
// FrameEnd of the stream is already waiting behind it in the display worker. A replay, or a burst
// after a stall, shows only its last frame. Every operation is still applied, in order: only the
// presents are skipped. A skipped frame gets no `Presented`; the next one covers it, since acks
// are cumulative.

export class FastForward {
  /** FrameEnds that arrived and whose turn hasn't come. */
  #waiting = 0;
  /** Frames skipped. */
  skipped = 0;

  /** A FrameEnd arrived: it waits behind what came before it. */
  arrived(): void {
    this.#waiting += 1;
  }

  /** A FrameEnd's turn came: whether to present it, which is only when no later one waits. */
  turn(): boolean {
    this.#waiting = Math.max(0, this.#waiting - 1);
    if (this.#waiting > 0) {
      this.skipped += 1;
      return false;
    }
    return true;
  }

  /** FrameEnds that arrived and whose turn hasn't come. */
  get waiting(): number {
    return this.#waiting;
  }

  /** A new attachment: nothing waits. */
  reset(): void {
    this.#waiting = 0;
  }
}
