// The page's lifecycle: pure, with an injectable clock and no DOM.
// It takes the document's visibility and the host's (a session's `visible`: a background
// tab is hidden whatever the document is), or the test hook's override, and gives the page's state
// (`visible`, `hidden`, or `away`: hidden for its whole grace, 60 s) and what to do about it:
// - send `Visibility` at each change of state;
// - stop presenting while hidden or away, and start again when visible;
// - present at once when visible again;
// - close the video decoder at away (it pre-empts Chromium's 90 s reclamation).
// It also sends `Lost` once for a picture lost (a reclaimed decoder, a lost WebGL context), until
// the picture is back.

export type PageState = 'visible' | 'hidden' | 'away';

/** What the lifecycle asks of the page. */
export type LifecycleAction =
  | { type: 'visibility'; state: PageState }
  | { type: 'presenting'; on: boolean }
  | { type: 'presentNow' }
  | { type: 'closeDecoder' }
  | { type: 'lost' };

/** The clock: the page's timers, or a test's. */
export interface LifecycleClock {
  setTimeout(f: () => void, ms: number): unknown;
  clearTimeout(handle: unknown): void;
}

/** A page hidden this long without a break is away. */
export const AWAY_GRACE_MS = 60_000;

export class Lifecycle {
  readonly #act: (action: LifecycleAction) => void;
  readonly #clock: LifecycleClock;
  #documentHidden = false;
  /** The host hides the session's container. */
  #hostHidden = false;
  /** The test hook's override: `null` follows the document. */
  #override: 'visible' | 'hidden' | null = null;
  /** The grace until the next override, or the page's. */
  #graceMs = AWAY_GRACE_MS;
  #state: PageState = 'visible';
  #timer: unknown = null;
  /** `Lost` went for a picture that isn't back yet. */
  #lostSent = false;

  constructor(act: (action: LifecycleAction) => void, clock: LifecycleClock) {
    this.#act = act;
    this.#clock = clock;
  }

  get state(): PageState {
    return this.#state;
  }

  /** The document's visibility changed (`visibilitychange`). */
  documentHidden(hidden: boolean): void {
    this.#documentHidden = hidden;
    this.#update();
  }

  /** The host hid or showed the session's container (a session's `visible`). */
  hostHidden(hidden: boolean): void {
    this.#hostHidden = hidden;
    this.#update();
  }

  /** The test hook's `setVisibility`: `null` follows the document again. `graceMs` replaces the
   * grace until the next call. */
  override(state: 'visible' | 'hidden' | null, graceMs?: number): void {
    this.#override = state;
    this.#graceMs = graceMs ?? AWAY_GRACE_MS;
    this.#update();
  }

  /** The page lost its picture: `Lost` goes once, until `recovered()`. */
  lost(): void {
    if (this.#lostSent) return;
    this.#lostSent = true;
    this.#act({ type: 'lost' });
  }

  /** The picture is back (a new attachment, or a stream that starts again): a later loss sends
   * `Lost` again. */
  recovered(): void {
    this.#lostSent = false;
  }

  #hidden(): boolean {
    return this.#override === null ? this.#documentHidden || this.#hostHidden : this.#override === 'hidden';
  }

  #update(): void {
    const hidden = this.#hidden();
    if (!hidden) {
      this.#cancel();
      if (this.#state === 'visible') return;
      this.#state = 'visible';
      this.#act({ type: 'visibility', state: 'visible' });
      this.#act({ type: 'presenting', on: true });
      this.#act({ type: 'presentNow' });
      return;
    }
    if (this.#state === 'visible') {
      this.#state = 'hidden';
      this.#act({ type: 'presenting', on: false });
      this.#act({ type: 'visibility', state: 'hidden' });
    }
    // The grace runs from the hiding; a new grace while hidden restarts it.
    if (this.#state === 'hidden') {
      this.#cancel();
      this.#timer = this.#clock.setTimeout(() => this.#away(), this.#graceMs);
    }
  }

  #away(): void {
    this.#timer = null;
    if (this.#state !== 'hidden') return;
    this.#state = 'away';
    this.#act({ type: 'closeDecoder' });
    this.#act({ type: 'visibility', state: 'away' });
  }

  #cancel(): void {
    if (this.#timer !== null) {
      this.#clock.clearTimeout(this.#timer);
      this.#timer = null;
    }
  }
}
