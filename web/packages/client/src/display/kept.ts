// The canvas as it was a moment ago, while a person teaches a skill: a look asks for the screen as
// it was when the person acted, and this worker, busy with frames and pictures, may come to it
// after what the act did is drawn. Read then, the screen "before" some typing would hold the typing
// already, which nothing that comes after shows any more (hidden.ts). So the pictures drawn last
// are kept, each with when it was drawn, for as long as a demonstration goes on.

/** The most pictures kept, and the most bytes of them: on a large desktop, fewer. */
const MOST = 24;
const MOST_BYTES = 96 << 20;

/** A picture that was drawn, whole, and when. */
export interface Kept<T> {
  readonly at: number;
  readonly picture: T;
}

export class Pictures<T> {
  #kept: Kept<T>[] = [];
  readonly #letGo: (picture: T) => void;

  /** `letGo` is given each picture that is kept no longer. */
  constructor(letGo: (picture: T) => void = () => undefined) {
    this.#letGo = letGo;
  }

  /** Keeps `picture`, of `bytes`, drawn at `at`, and lets the oldest go. */
  keep(at: number, picture: T, bytes: number): void {
    this.#kept.push({ at, picture });
    while (this.#kept.length > 1 && (this.#kept.length > MOST || this.#kept.length * bytes > MOST_BYTES)) this.#letGo(this.#kept.shift()!.picture);
  }

  /** What was shown at `at`: the last drawn before it. Null when that isn't kept. One drawn within
   * the same millisecond may be what came of the act, so it isn't it. */
  asOf(at: number): T | null {
    return this.#kept.findLast((k) => k.at < at)?.picture ?? null;
  }

  clear(): void {
    for (const k of this.#kept.splice(0)) this.#letGo(k.picture);
  }
}
